use std::num::NonZeroU64;

use postgres::{Row, Transaction};
use situate_sync_protocol::{
    ManagementCode, RestartTarget, RestartVerificationReply, Scope, VerificationDeadline,
    VerificationState,
};

use super::{
    AccountAuth, CODE_ATTEMPTS, CODE_LIFETIME, CodeMac, MailDelivery, prune, random, sample_code,
    spend_email_request,
};
use crate::{
    Digest, Error, Result, Session, Store,
    genesis::OrdinaryReservation,
    read_digest,
    v1_restart::{authorize_restart, copy_text, drop_verifier, strict_restart_time},
};
use hmac::{KeyInit, Mac};

impl AccountAuth {
    pub fn start_restart_verification(
        &self,
        store: &mut Store,
        mail: &mut impl MailDelivery,
        session: &Session,
        target: RestartTarget,
    ) -> Result<VerificationDeadline> {
        let namespace = store.namespace;
        let mut tx = store.write()?;
        let successor = bound_successor(&mut tx, session, target, namespace)?;
        if let Some(record) = record_for_target(&mut tx, &successor, target)? {
            return deadline(&record);
        }
        let successor_scope = Scope {
            copy: target.successor,
            ..target.old_scope
        };
        let reservation = OrdinaryReservation::load(&mut tx, session, successor_scope, namespace)?;
        if reservation.is_published(&mut tx)? {
            tx.commit()?;
            return Err(Error::Denied);
        }
        reservation.verified_genesis(&mut tx)?;
        let mail_now = self.advance_clock(&mut tx)?;
        let (live, now) = check_live_until(&mut tx, &reservation, reservation.expires_at)?;
        if !live || tx.query_opt(
            "SELECT 1 FROM v1_staged_units WHERE copy_id = $1 AND NOT retained AND unit IS NOT NULL AND expires_at > $2 LIMIT 1",
            &[&successor, &now],
        )?.is_none() {
            tx.commit()?;
            return Err(Error::Denied);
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
        let expires_at = reservation
            .expires_at
            .min(now.checked_add(CODE_LIFETIME).ok_or(Error::InvalidClock)?);
        let verifier = self
            .restart_code_mac(id, code.expose().as_bytes())
            .finalize()
            .into_bytes();
        tx.execute(
            "INSERT INTO v1_restart_verifications (successor_id, first_entry_hash, id, expires_at, verifier, attempts_left)
             VALUES ($1, $2, $3, $4, $5, $6)",
            &[&successor, &&target.first_entry_hash[..], &&id[..], &expires_at, &verifier.as_slice(), &CODE_ATTEMPTS],
        )?;
        tx.commit()?;

        let delivered = mail.deliver_restart(&email, &code).is_ok();
        let mut tx = store.write()?;
        let live = if delivered {
            match OrdinaryReservation::load(&mut tx, session, successor_scope, namespace) {
                Ok(reservation) => check_live_until(&mut tx, &reservation, expires_at)?.0,
                Err(Error::Denied) => false,
                Err(error) => return Err(error),
            }
        } else {
            false
        };
        if live {
            tx.execute(
                "UPDATE v1_restart_verifications SET delivered = TRUE
                WHERE successor_id = $1 AND id = $2 AND verifier IS NOT NULL",
                &[&successor, &&id[..]],
            )?;
        } else {
            drop_verifier(&mut tx, &successor)?;
        }
        tx.commit()?;
        verification_deadline(id, expires_at)
    }

    pub fn verify_restart_code(
        &self,
        store: &mut Store,
        session: &Session,
        scope: Scope,
        id: Digest,
        code: &ManagementCode,
    ) -> Result<()> {
        let namespace = store.namespace;
        let mut tx = store.write()?;
        authorize_restart(&mut tx, session, scope, namespace)?;
        let row = tx.query_opt(
            "SELECT v.successor_id, v.expires_at, v.verifier, v.attempts_left, v.delivered, v.verified
               FROM v1_restart_verifications v JOIN v1_restarts s USING (successor_id)
              WHERE s.old_copy_id = $1 AND s.account_id = $2 AND s.caller_id = $3 AND v.id = $4",
            &[&copy_text(scope.copy), &session.account, &session.device, &&id[..]],
        )?.ok_or(Error::Denied)?;
        let successor: &str = row.try_get(0)?;
        let copy = successor.parse().map_err(|_| Error::CorruptData)?;
        let reservation =
            OrdinaryReservation::load(&mut tx, session, Scope { copy, ..scope }, namespace)?;
        let Some(verifier) = row.try_get::<_, Option<&[u8]>>(2)? else {
            return Err(Error::Denied);
        };
        if !row.try_get::<_, bool>(4)? {
            return Err(Error::Denied);
        }
        if !check_live_until(&mut tx, &reservation, row.try_get(1)?)?.0 {
            drop_verifier(&mut tx, successor)?;
            tx.commit()?;
            return Err(Error::Denied);
        }
        let verified: bool = row.try_get(5)?;
        let matches = self
            .restart_code_mac(id, code.as_bytes())
            .verify_slice(verifier)
            .is_ok();
        if matches && !verified {
            tx.execute(
                "UPDATE v1_restart_verifications SET verified = TRUE WHERE successor_id = $1",
                &[&successor],
            )?;
        } else if !matches {
            if row.try_get::<_, i64>(3)? == 1 {
                drop_verifier(&mut tx, successor)?;
            } else {
                tx.execute("UPDATE v1_restart_verifications SET attempts_left = attempts_left - 1 WHERE successor_id = $1", &[&successor])?;
            }
        }
        tx.commit()?;
        if matches { Ok(()) } else { Err(Error::Denied) }
    }

    fn restart_code_mac(&self, id: Digest, code: &[u8]) -> CodeMac {
        let mut mac = CodeMac::new_from_slice(&self.code_key).expect("HMAC accepts any key length");
        mac.update(b"situate-sync/email-restart/v1\0");
        mac.update(&id);
        mac.update(code);
        mac
    }
}

impl Store {
    pub fn v1_restart_verification_status(
        &mut self,
        session: &Session,
        target: RestartTarget,
    ) -> Result<RestartVerificationReply> {
        let namespace = self.namespace;
        let mut tx = self.write()?;
        let successor = bound_successor(&mut tx, session, target, namespace)?;
        let Some(record) = record_for_target(&mut tx, &successor, target)? else {
            return Ok(RestartVerificationReply::NotRecorded);
        };
        let deadline = deadline(&record)?;
        if record.try_get::<_, bool>(5)? {
            return Ok(RestartVerificationReply::Recorded {
                deadline,
                state: VerificationState::Consumed,
            });
        }
        if !record.try_get::<_, bool>(3)? {
            return Ok(RestartVerificationReply::Recorded {
                deadline,
                state: VerificationState::Unusable,
            });
        }
        let reservation = OrdinaryReservation::load(
            &mut tx,
            session,
            Scope {
                copy: target.successor,
                ..target.old_scope
            },
            namespace,
        )?;
        // Persist the clock watermark so observing an expiry cannot be undone by clock rollback.
        let state = if !check_live_until(&mut tx, &reservation, record.try_get(1)?)?.0 {
            VerificationState::Unusable
        } else if record.try_get::<_, bool>(4)? {
            VerificationState::Verified
        } else {
            VerificationState::Pending
        };
        tx.commit()?;
        Ok(RestartVerificationReply::Recorded { deadline, state })
    }
}

fn check_live_until(
    tx: &mut Transaction<'_>,
    reservation: &OrdinaryReservation,
    deadline: i64,
) -> Result<(bool, i64)> {
    let now = strict_restart_time(tx)?;
    if deadline <= now || !reservation.live(tx, now)? {
        return Ok((false, now));
    }
    let now = strict_restart_time(tx)?;
    Ok((deadline > now && reservation.expires_at > now, now))
}

fn bound_successor(
    tx: &mut Transaction<'_>,
    session: &Session,
    target: RestartTarget,
    namespace: Digest,
) -> Result<String> {
    authorize_restart(tx, session, target.old_scope, namespace)?;
    let successor = copy_text(target.successor);
    let bound: String = tx
        .query_opt(
            "SELECT s.successor_id FROM v1_restarts s
         WHERE s.old_copy_id = $1 AND s.account_id = $2 AND s.caller_id = $3 AND s.cutover = $4
           AND NOT EXISTS (SELECT 1 FROM v1_deleted_copies WHERE copy_id = s.successor_id)",
            &[
                &copy_text(target.old_scope.copy),
                &session.account,
                &session.device,
                &&target.cutover[..],
            ],
        )?
        .ok_or(Error::Denied)?
        .try_get(0)?;
    if bound != successor {
        return Err(Error::Conflict);
    }
    Ok(successor)
}

fn record_for_target(
    tx: &mut Transaction<'_>,
    successor: &str,
    target: RestartTarget,
) -> Result<Option<Row>> {
    let record = tx.query_opt(
        "SELECT v.id, v.expires_at, v.first_entry_hash, v.delivered AND v.verifier IS NOT NULL, v.verified,
                EXISTS (SELECT 1 FROM v1_restart_cutovers c WHERE c.successor_id = v.successor_id AND c.rejection IS NULL)
         FROM v1_restart_verifications v WHERE v.successor_id = $1",
        &[&successor],
    )?;
    if let Some(row) = &record
        && read_digest(row, 2)? != target.first_entry_hash
    {
        return Err(Error::Conflict);
    }
    Ok(record)
}

fn deadline(row: &Row) -> Result<VerificationDeadline> {
    verification_deadline(read_digest(row, 0)?, row.try_get(1)?)
}

pub(super) fn verification_deadline(
    transaction: Digest,
    expires_at: i64,
) -> Result<VerificationDeadline> {
    let expires = u64::try_from(expires_at)
        .ok()
        .and_then(NonZeroU64::new)
        .ok_or(Error::CorruptData)?;
    Ok(VerificationDeadline {
        transaction,
        expires,
    })
}
