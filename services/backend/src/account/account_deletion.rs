use postgres::Transaction;

use super::{
    AccountAuth, CODE_ATTEMPTS, CODE_LIFETIME, CodeMac, CodeRequest, MailDelivery, prune, random,
    sample_code, spend_email_request,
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
        if !spend_email_request(&mut tx, &email, now)? {
            tx.commit()?;
            return Ok(CodeRequest::Throttled);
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
        })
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

fn address(tx: &mut Transaction<'_>, account: &str) -> Result<String> {
    Ok(tx
        .query_opt(
            "SELECT email FROM account_emails WHERE account_id = $1",
            &[&account],
        )?
        .ok_or(Error::CorruptData)?
        .try_get(0)?)
}

fn delete_account(tx: &mut Transaction<'_>, account: &str) -> Result<()> {
    let email = address(tx, account)?;
    tx.execute("INSERT INTO deleted_accounts VALUES ($1)", &[&account])?;
    let ids = tx
        .query(
            "INSERT INTO account_deleted_copies
         SELECT id FROM copies WHERE account_id = $1
         UNION ALL SELECT copy_id FROM v1_reservations WHERE account_id = $1
         RETURNING id",
            &[&account],
        )?
        .into_iter()
        .map(|row| row.try_get::<_, String>(0))
        .collect::<std::result::Result<Vec<_>, _>>()?;

    // Clear the legacy head before removing the publications it references.
    tx.execute(
        "UPDATE copies SET head = NULL WHERE account_id = $1",
        &[&account],
    )?;
    for table in ["revision_units", "publications", "grants"] {
        tx.execute(
            &format!("DELETE FROM {table} WHERE copy_id = ANY($1)"),
            &[&ids],
        )?;
    }
    let released: i64 = tx
        .query_one(
            "WITH legacy AS (DELETE FROM units WHERE copy_id = ANY($1) RETURNING byte_length),
              v1 AS (DELETE FROM v1_staged_units WHERE copy_id = ANY($1)
                     RETURNING byte_length, unit IS NOT NULL AS charged)
         SELECT coalesce((SELECT sum(byte_length) FROM legacy),0)
              + coalesce((SELECT sum(byte_length) FROM v1 WHERE charged),0)",
            &[&ids],
        )?
        .try_get(0)?;
    if tx.execute(
        "UPDATE limits SET ciphertext_bytes = ciphertext_bytes - $1 WHERE id = 1 AND ciphertext_bytes >= $1",
        &[&released],
    )? != 1 {
        return Err(Error::CorruptData);
    }

    // Delete dependent rows before their genesis or reservation, including both ends of a restart.
    for table in [
        "v1_pairing_phases",
        "v1_pairing_admissions",
        "v1_pairing_attempts",
        "v1_pairing_receipts",
        "v1_deleted_copies",
        "v1_deletion_verifications",
        "v1_management_receipts",
        "v1_recovery_challenges",
        "v1_recovery_admissions",
        "v1_device_fences",
        "v1_genesis_rejections",
        "v1_genesis_recovery_records",
        "v1_recovery_replacements",
        "v1_first_publications",
        "v1_following_publications",
    ] {
        tx.execute(
            &format!("DELETE FROM {table} WHERE copy_id = ANY($1)"),
            &[&ids],
        )?;
    }
    for table in [
        "v1_restart_supersession_members",
        "v1_restart_cutovers",
        "v1_restart_verifications",
    ] {
        tx.execute(
            &format!("DELETE FROM {table} WHERE successor_id = ANY($1)"),
            &[&ids],
        )?;
    }
    tx.execute(
        "DELETE FROM v1_restart_reservation_rejections WHERE old_copy_id = ANY($1)",
        &[&ids],
    )?;
    tx.execute("DELETE FROM v1_restarts WHERE account_id = $1", &[&account])?;
    tx.execute("DELETE FROM v1_genesis WHERE copy_id = ANY($1)", &[&ids])?;
    for table in [
        "v1_reservations",
        "copies",
        "account_deletion_challenges",
        "sessions",
        "devices",
        "account_emails",
    ] {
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
