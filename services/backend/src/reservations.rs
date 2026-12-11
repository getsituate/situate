use postgres::Transaction;
use uuid::{Uuid, Variant, Version};

use crate::{Digest, Error, Result, Session, Store, allocate_copy_id, check_session};

const LIFETIME_SECONDS: i64 = 24 * 60 * 60;
const MAX_LIVE_RESERVATIONS_PER_ACCOUNT: i64 = 128;
const MAX_BINDINGS_PER_ACCOUNT: i64 = 8192;

#[derive(Clone, Copy)]
pub struct V1AccountScope {
    pub service: Digest,
    pub account: [u8; 16],
}

impl Store {
    pub fn v1_service_namespace(&self) -> Digest {
        self.namespace
    }

    pub fn v1_session_identity(&mut self, session: &Session) -> Result<([u8; 16], [u8; 16])> {
        let mut tx = self.read()?;
        check_session(&mut tx, session)?;
        Ok((
            canonical_uuid(&session.account)?,
            canonical_uuid(&session.device)?,
        ))
    }

    /// Action 32 takes only a creation ID: action, null copy and empty arguments are fixed,
    /// the namespace belongs to this store, and the actor comes from the current session.
    /// Capacity refusals do not bind new IDs. Exact retries return the original UUID even after expiry.
    pub fn reserve_v1_copy(
        &mut self,
        session: &Session,
        scope: V1AccountScope,
        creation_id: Digest,
    ) -> Result<[u8; 16]> {
        let namespace = self.namespace;
        let mut tx = self.write()?;
        authorize(&mut tx, session, scope, namespace)?;
        if let Some(copy) = receipt(&mut tx, session, &creation_id)? {
            return Ok(copy);
        }
        let now = observe_time(&mut tx)?;
        let counts = tx.query_one(
            "SELECT count(*), count(*) FILTER (WHERE expires_at > $2 AND s.successor_id IS NULL AND gone.copy_id IS NULL)
             FROM v1_reservations r LEFT JOIN v1_restarts s ON s.successor_id = r.copy_id
             LEFT JOIN v1_deleted_copies gone USING (copy_id) WHERE r.account_id = $1",
            &[&session.account, &now],
        )?;
        if counts.try_get::<_, i64>(0)? >= MAX_BINDINGS_PER_ACCOUNT
            || counts.try_get::<_, i64>(1)? >= MAX_LIVE_RESERVATIONS_PER_ACCOUNT
        {
            tx.commit()?;
            return Err(Error::Capacity("workspace reservations"));
        }
        let copy = allocate_copy_id(&mut tx)?;
        let expires_at = now
            .checked_add(LIFETIME_SECONDS)
            .ok_or(Error::InvalidClock)?;
        tx.execute(
            "INSERT INTO v1_reservations (copy_id, account_id, creator_id, creation_id, expires_at)
             VALUES ($1, $2, $3, $4, $5)",
            &[
                &copy.to_string(),
                &session.account,
                &session.device,
                &creation_id.as_slice(),
                &expires_at,
            ],
        )?;
        tx.commit()?;
        Ok(*copy.as_bytes())
    }

    /// Lookup uses the account scope of the original request, not the allocated copy scope.
    pub fn v1_reservation_receipt(
        &mut self,
        session: &Session,
        scope: V1AccountScope,
        creation_id: Digest,
    ) -> Result<Option<[u8; 16]>> {
        let namespace = self.namespace;
        let mut tx = self.read()?;
        authorize(&mut tx, session, scope, namespace)?;
        receipt(&mut tx, session, &creation_id)
    }

    /// Checks the current reservation for the creator. This is not a grant or a substitute
    /// for checking eligibility inside a transaction that mutates the copy.
    pub fn check_v1_reservation(
        &mut self,
        session: &Session,
        scope: V1AccountScope,
        copy: [u8; 16],
    ) -> Result<()> {
        let namespace = self.namespace;
        let mut tx = self.write()?;
        authorize(&mut tx, session, scope, namespace)?;
        let now = observe_time(&mut tx)?;
        let live: bool = tx
            .query_one(
                "SELECT EXISTS (SELECT 1 FROM v1_reservations
             WHERE copy_id = $1 AND account_id = $2 AND creator_id = $3 AND expires_at > $4
               AND NOT EXISTS (SELECT 1 FROM v1_deleted_copies WHERE copy_id = $1)
               AND NOT EXISTS (SELECT 1 FROM v1_restarts WHERE successor_id = $1))",
                &[
                    &Uuid::from_bytes(copy).to_string(),
                    &session.account,
                    &session.device,
                    &now,
                ],
            )?
            .try_get(0)?;
        tx.commit()?;
        if live { Ok(()) } else { Err(Error::Denied) }
    }
}

fn canonical_uuid(text: &str) -> Result<[u8; 16]> {
    let id = Uuid::parse_str(text).map_err(|_| Error::CorruptData)?;
    if id.get_version() != Some(Version::Random)
        || id.get_variant() != Variant::RFC4122
        || id.to_string() != text
    {
        return Err(Error::CorruptData);
    }
    Ok(*id.as_bytes())
}

pub(crate) fn authorize(
    tx: &mut Transaction<'_>,
    session: &Session,
    scope: V1AccountScope,
    namespace: Digest,
) -> Result<()> {
    check_session(tx, session)?;
    if scope.service != namespace || scope.account != canonical_uuid(&session.account)? {
        return Err(Error::Denied);
    }
    canonical_uuid(&session.device)?;
    Ok(())
}

fn receipt(
    tx: &mut Transaction<'_>,
    session: &Session,
    creation_id: &Digest,
) -> Result<Option<[u8; 16]>> {
    let row = tx.query_opt(
        "SELECT copy_id FROM v1_reservations r WHERE account_id = $1 AND creator_id = $2 AND creation_id = $3
          AND NOT EXISTS (SELECT 1 FROM v1_restarts s WHERE s.successor_id = r.copy_id)",
        &[&session.account, &session.device, &creation_id.as_slice()],
    )?;
    row.map(|row| canonical_uuid(row.try_get(0)?)).transpose()
}

pub(crate) fn observe_time(tx: &mut Transaction<'_>) -> Result<i64> {
    // A reservation can expire while this transaction waits for the row.
    tx.query_one("SELECT id FROM v1_deployment WHERE id = 1 FOR UPDATE", &[])?;
    // Persist observed time so a clock rollback cannot make an expired reservation live again.
    Ok(tx.query_one(
        "UPDATE v1_deployment SET clock_floor = greatest(clock_floor, floor(extract(epoch FROM clock_timestamp()))::bigint)
         WHERE id = 1 RETURNING clock_floor",
        &[],
    )?.try_get(0)?)
}

#[cfg(test)]
#[test]
fn account_uuid_maps_canonical_network_order_without_aliases() {
    assert_eq!(
        canonical_uuid("00112233-4455-4677-8899-aabbccddeeff").unwrap(),
        [
            0x00, 0x11, 0x22, 0x33, 0x44, 0x55, 0x46, 0x77, 0x88, 0x99, 0xaa, 0xbb, 0xcc, 0xdd,
            0xee, 0xff
        ],
    );
    for invalid in [
        "00112233-4455-4677-8899-AABBCCDDEEFF",
        "00112233445546778899aabbccddeeff",
        "00112233-4455-5677-8899-aabbccddeeff",
        "00112233-4455-4677-c899-aabbccddeeff",
    ] {
        assert!(matches!(canonical_uuid(invalid), Err(Error::CorruptData)));
    }
}
