use postgres::Transaction;

use super::{
    AccountAuth, CODE_ATTEMPTS, CODE_LIFETIME, CodeMac, CodeRequest, MailDelivery, address, prune,
    random, sample_code, spend_email_request,
};
use crate::{Digest, Error, Result, Session, Store, check_session};
use hmac::{KeyInit, Mac};

impl AccountAuth {
    pub fn request_account_deletion_code(
        &self,
        store: &mut Store,
        mail: &mut impl MailDelivery,
        session: &Session,
        account: &str,
    ) -> Result<CodeRequest> {
        let mut tx = store.write()?;
        authorize(&mut tx, session, account)?;
        let email = address(&mut tx, account)?;
        let now = self.advance_clock(&mut tx)?;
        prune(&mut tx, now)?;
        if let Some(retry_after_seconds) =
            spend_email_request(&mut tx, &email, now, super::MailPurpose::Verification)?
        {
            tx.commit()?;
            return Ok(CodeRequest::Throttled {
                retry_after_seconds,
            });
        }
        let id = random::<32>()?;
        let code = sample_code(|| Ok(u32::from_ne_bytes(random()?)))?;
        let verifier = self
            .account_deletion_mac(&id, code.expose())
            .finalize()
            .into_bytes();
        let expires = now + CODE_LIFETIME;
        tx.execute(
            "INSERT INTO account_deletion_challenges VALUES ($1,$2,$3,$4,$5,$6,$7,FALSE)
             ON CONFLICT (account_id, device_id) DO UPDATE SET
             session_digest = excluded.session_digest, id = excluded.id, expires_at = excluded.expires_at,
             verifier = excluded.verifier, attempts_left = excluded.attempts_left, delivered = FALSE",
            &[&account, &session.device, &session.digest.as_slice(), &id.as_slice(), &expires,
              &verifier.as_slice(), &(CODE_ATTEMPTS as i16)],
        )?;
        tx.commit()?;

        let delivered = mail.deliver_account_deletion(&email, &code).is_ok();
        self.timed_decision(store, |tx, now| {
            if delivered
                && tx.execute(
                    "UPDATE account_deletion_challenges c SET delivered = TRUE
                 WHERE id = $1 AND expires_at > $2 AND EXISTS (
                     SELECT 1 FROM sessions s WHERE s.digest = c.session_digest
                         AND s.account_id = c.account_id AND s.device_id = c.device_id)",
                    &[&id.as_slice(), &now],
                )? == 1
            {
                Ok(CodeRequest::Sent(hex::encode(id)))
            } else {
                tx.execute(
                    "DELETE FROM account_deletion_challenges WHERE id = $1",
                    &[&id.as_slice()],
                )?;
                Ok(CodeRequest::Unavailable)
            }
        })
    }

    pub fn verify_account_deletion_code(
        &self,
        store: &mut Store,
        session: &Session,
        account: &str,
        challenge: &str,
        code: &str,
    ) -> Result<()> {
        let id = super::decode_token(challenge)?;
        self.timed_decision(store, |tx, now| {
            authorize(tx, session, account)?;
            let row = tx.query_opt(
                "SELECT verifier, attempts_left FROM account_deletion_challenges
                 WHERE id = $1 AND account_id = $2 AND device_id = $3 AND session_digest = $4
                   AND expires_at > $5 AND delivered AND verifier IS NOT NULL",
                &[&id.as_slice(), &account, &session.device, &session.digest.as_slice(), &now],
            )?.ok_or(Error::Denied)?;
            let valid = code.len() == 6 && code.bytes().all(|byte| byte.is_ascii_digit())
                && self.account_deletion_mac(&id, code).verify_slice(row.try_get(0)?).is_ok();
            if valid {
                tx.execute(
                    "UPDATE account_deletion_challenges SET verifier = NULL, attempts_left = 0 WHERE id = $1",
                    &[&id.as_slice()],
                )?;
                return Ok(());
            }
            if row.try_get::<_, i16>(1)? == 1 {
                tx.execute("DELETE FROM account_deletion_challenges WHERE id = $1", &[&id.as_slice()])?;
            } else {
                tx.execute("UPDATE account_deletion_challenges SET attempts_left = attempts_left - 1 WHERE id = $1", &[&id.as_slice()])?;
            }
            Err(Error::Denied)
        })
    }

    pub fn confirm_account_deletion(
        &self,
        store: &mut Store,
        session: &Session,
        account: &str,
        challenge: &str,
    ) -> Result<()> {
        let id = super::decode_token(challenge)?;
        self.timed_decision(store, |tx, now| {
            authorize(tx, session, account)?;
            if tx
                .query_opt(
                    "SELECT 1 FROM account_deletion_challenges
                 WHERE id = $1 AND account_id = $2 AND device_id = $3 AND session_digest = $4
                   AND expires_at > $5 AND delivered AND verifier IS NULL",
                    &[
                        &id.as_slice(),
                        &account,
                        &session.device,
                        &session.digest.as_slice(),
                        &now,
                    ],
                )?
                .is_none()
            {
                return Err(Error::Denied);
            }
            delete_account(tx, account)
        })?;
        store.refresh_listeners();
        Ok(())
    }

    fn account_deletion_mac(&self, id: &Digest, code: &str) -> CodeMac {
        let mut mac = CodeMac::new_from_slice(&self.code_key).expect("HMAC accepts any key length");
        mac.update(b"situate-sync/email-account-deletion/v1\0");
        mac.update(id);
        mac.update(code.as_bytes());
        mac
    }
}

fn authorize(tx: &mut Transaction<'_>, session: &Session, account: &str) -> Result<()> {
    if account != session.account {
        return Err(Error::Denied);
    }
    check_session(tx, session)
}

fn delete_account(tx: &mut Transaction<'_>, account: &str) -> Result<()> {
    let email = address(tx, account)?;
    tx.execute(
        "INSERT INTO retired_identifiers VALUES ('account', $1)",
        &[&account],
    )?;
    crate::sync::delete_account_copies(tx, account)?;
    for table in ["account_deletion_challenges", "sessions", "devices"] {
        tx.execute(
            &format!("DELETE FROM {table} WHERE account_id = $1"),
            &[&account],
        )?;
    }
    for table in ["email_challenges", "creation_tickets", "email_requests"] {
        tx.execute(&format!("DELETE FROM {table} WHERE email = $1"), &[&email])?;
    }
    tx.execute("DELETE FROM accounts WHERE id = $1", &[&account])?;
    Ok(())
}
