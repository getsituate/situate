use hmac::{KeyInit, Mac};
use situate_sync_protocol::{ManagementCode, Scope, VerificationDeadline};

use super::{
    AccountAuth, CODE_ATTEMPTS, CODE_LIFETIME, CodeMac, MailDelivery, prune, random,
    restart::verification_deadline, sample_code, spend_email_request,
};
use crate::{
    Digest, Error, Result, Session, Store, read_digest,
    v1_management::owned_published_copy,
    v1_restart::{require_active_copy, strict_restart_time},
};

impl AccountAuth {
    pub fn start_deletion_verification(
        &self,
        store: &mut Store,
        mail: &mut impl MailDelivery,
        session: &Session,
        scope: Scope,
    ) -> Result<VerificationDeadline> {
        let namespace = store.namespace;
        let mut tx = store.write()?;
        let copy = owned_published_copy(&mut tx, session, scope, namespace)?;
        require_active_copy(&mut tx, &copy)?;
        let mail_now = self.advance_clock(&mut tx)?;
        let now = strict_restart_time(&mut tx)?;
        // Action 55 has no request ID. Reuse an unexpired issuance without replacing its proof.
        if let Some(row) = tx.query_opt(
            "SELECT id, expires_at FROM v1_deletion_verifications
             WHERE copy_id = $1 AND device_id = $2 AND expires_at > $3",
            &[&copy, &session.device, &now],
        )? {
            let deadline = verification_deadline(read_digest(&row, 0)?, row.try_get(1)?)?;
            tx.commit()?;
            return Ok(deadline);
        }
        let email: String = tx
            .query_opt(
                "SELECT email FROM account_emails WHERE account_id = $1",
                &[&session.account],
            )?
            .ok_or(Error::Denied)?
            .try_get(0)?;
        prune(&mut tx, mail_now)?;
        if !spend_email_request(&mut tx, &email, mail_now)? {
            tx.commit()?;
            return Err(Error::Capacity("verification email requests"));
        }
        let id = random::<32>()?;
        let code = sample_code(|| Ok(u32::from_ne_bytes(random()?)))?;
        let expires = now.checked_add(CODE_LIFETIME).ok_or(Error::InvalidClock)?;
        let verifier = self
            .deletion_code_mac(id, code.expose().as_bytes())
            .finalize()
            .into_bytes();
        tx.execute(
            "INSERT INTO v1_deletion_verifications (copy_id, device_id, id, expires_at, verifier, attempts_left)
             VALUES ($1,$2,$3,$4,$5,$6) ON CONFLICT (copy_id, device_id) DO UPDATE SET
             id = excluded.id, expires_at = excluded.expires_at, verifier = excluded.verifier,
             attempts_left = excluded.attempts_left, delivered = FALSE, verified = FALSE",
            &[&copy, &session.device, &id.as_slice(), &expires, &verifier.as_slice(), &(CODE_ATTEMPTS as i16)],
        )?;
        tx.commit()?;

        let delivered = mail.deliver_deletion(&email, &code).is_ok();
        let mut tx = store.write()?;
        let now = strict_restart_time(&mut tx)?;
        let live = if delivered && now < expires {
            match owned_published_copy(&mut tx, session, scope, namespace)
                .and_then(|_| require_active_copy(&mut tx, &copy))
            {
                Ok(()) => true,
                Err(Error::Denied) => false,
                Err(error) => return Err(error),
            }
        } else {
            false
        };
        let accepted = live && tx.execute(
            "UPDATE v1_deletion_verifications SET delivered = TRUE WHERE id = $1 AND copy_id = $2 AND device_id = $3",
            &[&id.as_slice(), &copy, &session.device],
        )? == 1;
        if !accepted {
            tx.execute(
                "DELETE FROM v1_deletion_verifications WHERE id = $1",
                &[&id.as_slice()],
            )?;
        }
        tx.commit()?;
        if accepted {
            verification_deadline(id, expires)
        } else {
            Err(Error::Denied)
        }
    }

    pub fn verify_management_code(
        &self,
        store: &mut Store,
        session: &Session,
        scope: Scope,
        id: Digest,
        code: &ManagementCode,
    ) -> Result<()> {
        let namespace = store.namespace;
        let mut tx = store.write()?;
        let copy = owned_published_copy(&mut tx, session, scope, namespace)?;
        let Some(row) = tx.query_opt(
            "SELECT expires_at, verifier, attempts_left, delivered FROM v1_deletion_verifications
             WHERE id = $1 AND copy_id = $2 AND device_id = $3",
            &[&id.as_slice(), &copy, &session.device],
        )?
        else {
            tx.rollback()?;
            return self.verify_restart_code(store, session, scope, id, code);
        };
        require_active_copy(&mut tx, &copy)?;
        let now = strict_restart_time(&mut tx)?;
        let expired = row.try_get::<_, i64>(0)? <= now;
        let delivered: bool = row.try_get(3)?;
        let matches = delivered
            && !expired
            && self
                .deletion_code_mac(id, code.as_bytes())
                .verify_slice(row.try_get(1)?)
                .is_ok();
        if matches {
            tx.execute(
                "UPDATE v1_deletion_verifications SET verified = TRUE WHERE id = $1",
                &[&id.as_slice()],
            )?;
        } else if expired || (delivered && row.try_get::<_, i16>(2)? == 1) {
            tx.execute(
                "DELETE FROM v1_deletion_verifications WHERE id = $1",
                &[&id.as_slice()],
            )?;
        } else if delivered {
            tx.execute("UPDATE v1_deletion_verifications SET attempts_left = attempts_left - 1 WHERE id = $1", &[&id.as_slice()])?;
        }
        tx.commit()?;
        if matches { Ok(()) } else { Err(Error::Denied) }
    }

    fn deletion_code_mac(&self, id: Digest, code: &[u8]) -> CodeMac {
        let mut mac = CodeMac::new_from_slice(&self.code_key).expect("HMAC accepts any key length");
        mac.update(b"situate-sync/email-deletion/v1\0");
        mac.update(&id);
        mac.update(code);
        mac
    }
}
