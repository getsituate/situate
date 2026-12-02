use std::collections::BTreeSet;

use postgres::Transaction;
use sha2::{Digest as _, Sha256};

use crate::{
    Digest, Error, Result, Session, Store, check_grant, check_id, new_id, read_digest,
    units::read_verified_unit,
};

const MAX_PAYLOADS: usize = 256;
const MAX_PUBLICATIONS_PER_ACCOUNT: i64 = 8192;

#[derive(Clone, Copy, Debug)]
pub struct Publication<'a> {
    pub id: &'a str,
    pub expected_head: Option<&'a str>,
    pub manifest: &'a str,
    pub payloads: &'a [&'a str],
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Head {
    pub revision: String,
    pub manifest: String,
    pub payloads: Vec<String>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Rejection {
    StaleHead,
    MissingMaterial,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PublicationOutcome {
    Committed { revision: String },
    Rejected(Rejection),
    NotRecorded,
}

impl Store {
    pub fn head(&mut self, session: &Session, copy: &str) -> Result<Option<Head>> {
        check_id(copy)?;
        let mut tx = self.read()?;
        check_grant(&mut tx, session, copy)?;
        let Some(revision) = current_head(&mut tx, copy)? else {
            return Ok(None);
        };
        let rows = tx.query(
            "SELECT unit_id FROM revision_units WHERE copy_id = $1 AND revision = $2 ORDER BY ordinal",
            &[&copy, &revision],
        )?;
        let mut units = rows
            .into_iter()
            .map(|row| String::from_utf8(row.try_get(0)?).map_err(|_| Error::CorruptData));
        let manifest = units.next().transpose()?.ok_or(Error::CorruptData)?;
        let payloads = units.collect::<Result<_>>()?;
        Ok(Some(Head {
            revision,
            manifest,
            payloads,
        }))
    }

    /// Records a decision atomically with the head update. Missing material and stale heads
    /// are final for this ID; a revised request needs a new one.
    pub fn publish(
        &mut self,
        session: &Session,
        copy: &str,
        request: Publication<'_>,
    ) -> Result<PublicationOutcome> {
        check_id(copy)?;
        let fingerprint = request.fingerprint()?;
        let mut tx = self.write()?;
        check_grant(&mut tx, session, copy)?;
        if let Some((saved_fingerprint, outcome)) = receipt(&mut tx, session, copy, request.id)? {
            return if fingerprint == saved_fingerprint {
                Ok(outcome)
            } else {
                Err(Error::Conflict)
            };
        }
        let count: i64 = tx.query_one(
            "SELECT count(*) FROM copies c JOIN publications p ON p.copy_id = c.id WHERE c.account_id = $1",
            &[&session.account],
        )?.try_get(0)?;
        if count >= MAX_PUBLICATIONS_PER_ACCOUNT {
            return Err(Error::Capacity("publication receipts"));
        }
        let rejection = if current_head(&mut tx, copy)?.as_deref() != request.expected_head {
            Some(Rejection::StaleHead)
        } else if !has_material(&mut tx, copy, request)? {
            Some(Rejection::MissingMaterial)
        } else {
            None
        };
        if let Some(reason) = rejection {
            let code = match reason {
                Rejection::StaleHead => "stale_head",
                Rejection::MissingMaterial => "missing_material",
            };
            tx.execute(
                "INSERT INTO publications (copy_id, device_id, operation_id, request_digest, rejection)
                 VALUES ($1, $2, $3, $4, $5)",
                &[&copy, &session.device, &request.id.as_bytes(), &fingerprint.as_slice(), &code],
            )?;
            tx.commit()?;
            return Ok(PublicationOutcome::Rejected(reason));
        }

        let revision = new_id();
        tx.execute(
            "INSERT INTO publications (copy_id, device_id, operation_id, request_digest, revision)
             VALUES ($1, $2, $3, $4, $5)",
            &[
                &copy,
                &session.device,
                &request.id.as_bytes(),
                &fingerprint.as_slice(),
                &revision,
            ],
        )?;
        retain_material(&mut tx, copy, &revision, request)?;
        tx.execute(
            "UPDATE copies SET head = $2 WHERE id = $1",
            &[&copy, &revision],
        )?;
        tx.commit()?;
        Ok(PublicationOutcome::Committed { revision })
    }

    /// `NotRecorded` does not exclude a concurrent publication that has yet to commit.
    pub fn publication_status(
        &mut self,
        session: &Session,
        copy: &str,
        operation_id: &str,
    ) -> Result<PublicationOutcome> {
        check_id(copy)?;
        check_id(operation_id)?;
        let mut tx = self.read()?;
        check_grant(&mut tx, session, copy)?;
        Ok(match receipt(&mut tx, session, copy, operation_id)? {
            Some((_, outcome)) => outcome,
            None => PublicationOutcome::NotRecorded,
        })
    }
}

impl<'a> Publication<'a> {
    fn units(self) -> impl Iterator<Item = &'a str> {
        std::iter::once(self.manifest).chain(self.payloads.iter().copied())
    }

    fn fingerprint(self) -> Result<Digest> {
        check_id(self.id)?;
        if self.payloads.len() > MAX_PAYLOADS {
            return Err(Error::Invalid("publication payload count"));
        }
        let mut hash = Sha256::new();
        // Empty IDs are forbidden, leaving zero length to encode an absent head.
        if let Some(head) = self.expected_head {
            hash_id(&mut hash, head)?;
        } else {
            hash.update([0]);
        }
        let mut seen = BTreeSet::new();
        for id in self.units() {
            hash_id(&mut hash, id)?;
            if !seen.insert(id) {
                return Err(Error::Invalid("duplicate publication unit"));
            }
        }
        Ok(hash.finalize().into())
    }
}

fn hash_id(hash: &mut Sha256, id: &str) -> Result<()> {
    check_id(id)?;
    hash.update([id.len() as u8]);
    hash.update(id.as_bytes());
    Ok(())
}

fn current_head(tx: &mut Transaction<'_>, copy: &str) -> Result<Option<String>> {
    Ok(tx
        .query_one("SELECT head FROM copies WHERE id = $1", &[&copy])?
        .try_get(0)?)
}

fn has_material(tx: &mut Transaction<'_>, copy: &str, request: Publication<'_>) -> Result<bool> {
    let ids: Vec<_> = request.units().map(str::as_bytes).collect();
    let count: i64 = tx
        .query_one(
            "SELECT count(*) FROM units WHERE copy_id = $1 AND id = ANY($2)",
            &[&copy, &ids],
        )?
        .try_get(0)?;
    Ok(count == ids.len() as i64)
}

fn retain_material(
    tx: &mut Transaction<'_>,
    copy: &str,
    revision: &str,
    request: Publication<'_>,
) -> Result<()> {
    let reference = tx.prepare("INSERT INTO revision_units VALUES ($1, $2, $3, $4)")?;
    let retain = tx.prepare(
        "UPDATE units SET retained = TRUE, expires_at = NULL
         WHERE copy_id = $1 AND id = $2 AND NOT retained",
    )?;
    for (ordinal, id) in request.units().enumerate() {
        // Recheck newly retained bytes without scanning already published history.
        read_verified_unit(tx, copy, id, false)?;
        tx.execute(
            &reference,
            &[&copy, &revision, &(ordinal as i32), &id.as_bytes()],
        )?;
        tx.execute(&retain, &[&copy, &id.as_bytes()])?;
    }
    Ok(())
}

fn receipt(
    tx: &mut Transaction<'_>,
    session: &Session,
    copy: &str,
    operation_id: &str,
) -> Result<Option<(Digest, PublicationOutcome)>> {
    let record = tx.query_opt(
        "SELECT request_digest, revision, rejection FROM publications WHERE copy_id = $1 AND device_id = $2 AND operation_id = $3",
        &[&copy, &session.device, &operation_id.as_bytes()],
    )?;
    let Some(row) = record else {
        return Ok(None);
    };
    let fingerprint = read_digest(&row, 0)?;
    let revision: Option<String> = row.try_get(1)?;
    let outcome = match (revision, row.try_get::<_, Option<&str>>(2)?) {
        (Some(revision), None) => PublicationOutcome::Committed { revision },
        (None, Some("stale_head")) => PublicationOutcome::Rejected(Rejection::StaleHead),
        (None, Some("missing_material")) => {
            PublicationOutcome::Rejected(Rejection::MissingMaterial)
        }
        _ => return Err(Error::CorruptData),
    };
    Ok(Some((fingerprint, outcome)))
}
