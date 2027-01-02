use std::{net::IpAddr, time::Duration};

use hmac::{Hmac, KeyInit, Mac};
use postgres::Transaction;
use sha2::{Digest as _, Sha256};

use crate::{Digest, Error, Limits, Result, Store, schema::SERVICE_LOCK};

const SLOTS: [i64; 2] = [0x5359_4e43_0000_0004, 0x5359_4e43_0000_0005];
const MAINTENANCE: i64 = 0x5359_4e43_0000_0006;

// STARTUP_LOCK serializes joins. Only a sole member can upgrade the shared
// legacy lock and establish the contract for the next pair.
pub(crate) fn join(
    tx: &mut Transaction<'_>,
    namespace: Digest,
    limits: Limits,
    policy: Digest,
) -> Result<()> {
    if !try_lock(tx, SLOTS[0])? && !try_lock(tx, SLOTS[1])? {
        return Err(Error::StoreLocked);
    }
    let contract = Sha256::new()
        .chain_update(b"situate-sync/overlap/v1")
        .chain_update(namespace)
        .chain_update(limits.account_bytes.to_be_bytes())
        .chain_update(limits.staging_bytes.to_be_bytes())
        .chain_update(policy)
        .finalize();
    let alone = tx
        .query_one("SELECT pg_try_advisory_xact_lock($1)", &[&SERVICE_LOCK])?
        .get::<_, bool>(0);
    if alone
        && !tx
            .query_one("SELECT to_regnamespace('admission') IS NOT NULL", &[])?
            .get::<_, bool>(0)
    {
        tx.batch_execute(
            "CREATE SCHEMA admission;
             CREATE UNLOGGED TABLE admission.contract (
                 version integer PRIMARY KEY, digest bytea NOT NULL);
             CREATE UNLOGGED TABLE admission.sources (
                 kind text NOT NULL, source bytea NOT NULL, expires timestamptz NOT NULL,
                 attempts integer NOT NULL, PRIMARY KEY (kind, source));
             CREATE UNLOGGED TABLE admission.attempts (
                 kind text NOT NULL, source bytea, recipient bytea, expires timestamptz NOT NULL);",
        )?;
    }
    crate::schema::check_auxiliary_schema(
        tx,
        "'admission'",
        "597c03f2c630b3e11f28a80f57f688038fc036dd6128a06f5f4bf6ee4fe6ca15",
    )?;
    if alone {
        tx.execute(
            "INSERT INTO admission.contract VALUES (1,$1)
             ON CONFLICT (version) DO UPDATE SET digest = excluded.digest",
            &[&contract.as_slice()],
        )?;
    }
    let rows = tx.query("SELECT version, digest FROM admission.contract", &[])?;
    if rows.len() != 1
        || rows[0].try_get::<_, i32>(0)? != 1
        || rows[0].try_get::<_, &[u8]>(1)? != contract.as_slice()
    {
        return Err(Error::IncompatibleStore);
    }
    Ok(())
}

fn try_lock(db: &mut impl postgres::GenericClient, key: i64) -> Result<bool> {
    Ok(db
        .query_one("SELECT pg_try_advisory_lock($1)", &[&key])?
        .try_get(0)?)
}

impl Store {
    pub fn owns_maintenance(&mut self) -> Result<bool> {
        if !self.maintenance_owner {
            self.maintenance_owner = try_lock(self.db.get_mut(), MAINTENANCE)?;
        }
        Ok(self.maintenance_owner)
    }

    pub fn expire_admission(&mut self) -> Result<()> {
        if self.overlaps() {
            let mut tx = self.write()?;
            tx.batch_execute("DELETE FROM admission.sources WHERE expires <= statement_timestamp();
                              DELETE FROM admission.attempts WHERE expires <= statement_timestamp()")?;
            tx.commit()?;
        }
        Ok(())
    }

    fn tag(&self, value: &[u8]) -> Result<Digest> {
        let key = self.overlap.ok_or(Error::IncompatibleStore)?;
        let mut mac = Hmac::<Sha256>::new_from_slice(&key).expect("fixed key");
        mac.update(value);
        Ok(mac.finalize().into_bytes().into())
    }

    pub(crate) fn spend_source(
        &mut self,
        kind: &str,
        ip: IpAddr,
        window: Duration,
        limit: u32,
        capacity: usize,
    ) -> Result<bool> {
        let source = self.tag(ip.to_string().as_bytes())?;
        let mut tx = self.write()?;
        // Each kind has a single fixed window starting at its first request.
        let admitted = tx.execute(
            "WITH active AS (
                SELECT source, expires FROM admission.sources
                WHERE kind = $1 AND expires > statement_timestamp()
             )
             INSERT INTO admission.sources AS s
             SELECT $1, $2, coalesce((SELECT expires FROM active LIMIT 1),
                 statement_timestamp() + $3 * interval '1 second'), 1
             WHERE (SELECT count(*) FROM active) < $4 OR EXISTS (SELECT FROM active WHERE source = $2)
             ON CONFLICT (kind, source) DO UPDATE SET expires = excluded.expires,
                 attempts = CASE WHEN s.expires <= statement_timestamp() THEN 1 ELSE s.attempts + 1 END
             WHERE s.expires <= statement_timestamp() OR s.attempts < $5",
            &[&kind, &source.as_slice(), &window.as_secs_f64(), &(capacity as i64), &(limit as i32)]
        )? == 1;
        tx.commit()?;
        Ok(admitted)
    }

    pub fn spend_rolling(
        &mut self,
        budget: RollingBudget,
        ip: Option<IpAddr>,
        recipient: Option<Digest>,
    ) -> Result<Option<u64>> {
        let source = ip
            .map(|ip| self.tag(ip.to_string().as_bytes()))
            .transpose()?;
        let recipient = recipient.map(|id| self.tag(&id)).transpose()?;
        let source = source.as_ref().map(Digest::as_slice);
        let recipient = recipient.as_ref().map(Digest::as_slice);
        let mut tx = self.write()?;
        let retry: i64 = tx.query_one(
            "WITH active AS (
                SELECT source, recipient, extract(epoch FROM expires - statement_timestamp()) AS remaining
                FROM admission.attempts WHERE kind = $1 AND expires > statement_timestamp()
             )
             SELECT ceil(greatest(0,
                (SELECT remaining FROM active ORDER BY remaining DESC OFFSET $4 LIMIT 1),
                (SELECT remaining FROM active WHERE source = $2 ORDER BY remaining DESC OFFSET $5 LIMIT 1),
                (SELECT remaining FROM active WHERE recipient = $3 ORDER BY remaining DESC OFFSET $6 LIMIT 1),
                (SELECT max(remaining) - $7::bigint FROM active WHERE recipient = $3)
             ))::bigint",
            &[
                &budget.kind, &source, &recipient,
                &(budget.total.saturating_sub(1) as i64),
                &(budget.per_source.saturating_sub(1) as i64),
                &(budget.per_recipient.saturating_sub(1) as i64),
                &(budget.window.saturating_sub(budget.cooldown).as_secs() as i64),
            ],
        )?.try_get(0)?;
        if retry > 0 {
            return Ok(Some(retry as u64));
        }
        tx.execute(
            "INSERT INTO admission.attempts VALUES ($1,$2,$3,statement_timestamp() + $4 * interval '1 second')",
            &[&budget.kind, &source, &recipient, &budget.window.as_secs_f64()],
        )?;
        tx.commit()?;
        Ok(None)
    }
}

#[derive(Clone, Copy)]
pub struct RollingBudget {
    pub kind: &'static str,
    pub window: Duration,
    pub total: usize,
    pub per_source: usize,
    pub per_recipient: usize,
    pub cooldown: Duration,
}
