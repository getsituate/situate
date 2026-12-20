use postgres::Transaction;
use situate_sync_protocol::{
    CopyCatalogPage, CopyCatalogRequest, CopyCatalogRow, CopyCatalogState, CopyDeviceStatus,
    MAX_COPY_CATALOG_DEVICES, UuidV4, VerifiedLog,
};
use uuid::Uuid;

use crate::{
    Error, Result, Session, Store, V1AccountScope, sync::genesis::OrdinaryReservation,
    sync::reservations::authorize,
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
             FROM workspaces r JOIN workspace_log p USING (copy_id)
             LEFT JOIN restarts cut ON cut.old_copy_id = r.copy_id AND cut.entry_hash IS NOT NULL
             WHERE r.account_id = $1 AND r.copy_id > $2 AND p.counter = 1 AND NOT r.deleted
               AND (cut.successor_id IS NULL OR EXISTS (
                   SELECT 1 FROM restart_members member
                   JOIN workspaces successor ON successor.copy_id = member.successor_id
                   WHERE member.successor_id = cut.successor_id AND member.device_id = $3
                     AND successor.account_id = r.account_id
                     AND NOT successor.deleted))
             ORDER BY r.copy_id LIMIT $4",
            &[
                &session.account,
                &after,
                &session.device,
                &i64::from(request.limit()),
            ],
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
            let published = OrdinaryReservation::published_for_cleanup(&mut tx, namespace, &copy)?;
            if published.log.scope().account != account.account {
                return Err(Error::CorruptData);
            }
            let devices = device_statuses(&mut tx, &session.account, &published.log)?;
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
    log: &VerifiedLog,
) -> Result<Vec<(UuidV4, CopyDeviceStatus)>> {
    let roster: Vec<String> = log
        .roster()
        .iter()
        .map(|member| Uuid::from_bytes(*member.device.as_bytes()).to_string())
        .collect();
    if roster.len() > MAX_COPY_CATALOG_DEVICES {
        return Err(Error::CorruptData);
    }
    let rows = tx.query(
        "SELECT d.id, s.device_id IS NOT NULL
         FROM devices d LEFT JOIN sessions s ON (s.account_id, s.device_id) = (d.account_id, d.id)
         WHERE d.account_id = $1 AND d.id = ANY($2) ORDER BY d.id",
        &[&account, &roster],
    )?;
    if rows.len() != roster.len() {
        return Err(Error::CorruptData);
    }
    rows.into_iter()
        .map(|row| {
            let status = if row.try_get(1)? {
                CopyDeviceStatus::Eligible
            } else {
                CopyDeviceStatus::SignedOut
            };
            Ok((uuid(row.try_get(0)?)?, status))
        })
        .collect()
}

fn uuid(text: &str) -> Result<UuidV4> {
    text.parse().map_err(|_| Error::CorruptData)
}
