use postgres::Transaction;
use situate_sync_protocol::{
    CopyCatalogPage, CopyCatalogRequest, CopyCatalogRow, CopyCatalogState, CopyDeviceStatus,
    MAX_COPY_CATALOG_DEVICES, UuidV4, VerifiedLog,
};
use uuid::Uuid;

use crate::{
    Error, Result, Session, Store, V1AccountScope, genesis::OrdinaryReservation,
    reservations::authorize,
};

impl Store {
    pub fn list_v1_copies(
        &mut self,
        session: &Session,
        request: CopyCatalogRequest,
    ) -> Result<CopyCatalogPage> {
        let namespace = self.namespace;
        let account = request.scope();
        let mut tx = self.read()?;
        authorize(
            &mut tx,
            session,
            V1AccountScope {
                service: account.service,
                account: *account.account.as_bytes(),
            },
            namespace,
        )?;
        // Canonical UUID text under C collation sorts in UUID byte order.
        let after = request
            .after()
            .map(|id| Uuid::from_bytes(*id.as_bytes()).to_string())
            .unwrap_or_default();
        let published = tx.query(
            "SELECT r.copy_id, cut.successor_id
             FROM v1_reservations r JOIN v1_first_publications p USING (copy_id)
             LEFT JOIN v1_restart_cutovers cut ON cut.old_copy_id = r.copy_id AND cut.rejection IS NULL
             WHERE r.account_id = $1 AND r.copy_id > $2 AND p.rejection IS NULL
               AND NOT EXISTS (SELECT 1 FROM v1_deleted_copies WHERE copy_id = r.copy_id)
               AND (cut.successor_id IS NULL OR EXISTS (
                   SELECT 1 FROM v1_restart_supersession_members member
                   JOIN v1_reservations successor ON successor.copy_id = member.successor_id
                   WHERE member.successor_id = cut.successor_id AND member.device_id = $3
                     AND successor.account_id = r.account_id
                     AND NOT EXISTS (SELECT 1 FROM v1_deleted_copies WHERE copy_id = successor.copy_id)))
             ORDER BY r.copy_id LIMIT $4",
            &[&session.account, &after, &session.device, &i64::from(request.limit())],
        )?;
        let mut rows = Vec::with_capacity(published.len());
        for row in published {
            let copy: String = row.try_get(0)?;
            let id = uuid(&copy)?;
            if let Some(successor) = row.try_get::<_, Option<&str>>(1)? {
                rows.push(CopyCatalogRow {
                    copy: id,
                    state: CopyCatalogState::Superseded {
                        successor: uuid(successor)?,
                    },
                });
                continue;
            }
            // A copy fence limits workspace access, not authenticated account metadata.
            let published = OrdinaryReservation::published_for_cleanup(&mut tx, namespace, &copy)?;
            if published.log.scope().account != account.account {
                return Err(Error::CorruptData);
            }
            let devices = device_statuses(&mut tx, &session.account, &copy, &published.log)?;
            rows.push(CopyCatalogRow {
                copy: id,
                state: CopyCatalogState::Active {
                    tip: published.log.tip().1,
                    devices,
                },
            });
        }
        Ok(CopyCatalogPage { rows })
    }
}

fn device_statuses(
    tx: &mut Transaction<'_>,
    account: &str,
    copy: &str,
    log: &VerifiedLog,
) -> Result<Vec<(UuidV4, CopyDeviceStatus)>> {
    let roster: Vec<String> = log
        .roster()
        .iter()
        .map(|member| Uuid::from_bytes(*member.device.as_bytes()).to_string())
        .collect();
    let overflow = MAX_COPY_CATALOG_DEVICES as i64 + 1;
    let rows = tx.query(
        "WITH fences AS (SELECT device_id FROM v1_device_fences WHERE copy_id = $1 LIMIT $4),
              ids AS (SELECT unnest($3::text[]) COLLATE \"C\" AS id UNION SELECT device_id FROM fences)
         SELECT ids.id, f.device_id IS NOT NULL, d.id IS NOT NULL
         FROM ids LEFT JOIN fences f ON f.device_id = ids.id
         LEFT JOIN devices d ON d.account_id = $2 AND d.id = ids.id
         ORDER BY ids.id LIMIT $4",
        &[&copy, &account, &roster, &overflow],
    )?;
    if rows.len() > MAX_COPY_CATALOG_DEVICES {
        return Err(Error::CorruptData);
    }
    rows.into_iter()
        .map(|row| {
            if !row.try_get::<_, bool>(2)? {
                return Err(Error::CorruptData);
            }
            let status = if row.try_get(1)? {
                CopyDeviceStatus::FencedOrRetired
            } else {
                CopyDeviceStatus::Eligible
            };
            Ok((uuid(row.try_get(0)?)?, status))
        })
        .collect()
}

fn uuid(text: &str) -> Result<UuidV4> {
    text.parse().map_err(|_| Error::CorruptData)
}
