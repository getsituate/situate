use situate_sync_protocol::{LabelRequest, Labels, UuidV4};
use uuid::Uuid;

use crate::{Error, Result, Session, Store, V1AccountScope, sync::reservations::authorize};

impl Store {
    pub fn v1_labels(
        &mut self,
        session: &Session,
        request: &LabelRequest,
    ) -> Result<Option<Labels>> {
        let namespace = self.namespace;
        let scope = request.scope();
        let scope = V1AccountScope {
            service: scope.service,
            account: *scope.account.as_bytes(),
        };
        match request {
            LabelRequest::Read {
                copies, devices, ..
            } => {
                let mut tx = self.read()?;
                authorize(&mut tx, session, scope, namespace)?;
                let copies: Vec<_> = copies.iter().copied().map(uuid_text).collect();
                let devices: Vec<_> = devices.iter().copied().map(uuid_text).collect();
                let copies = tx.query(
                    "SELECT r.copy_id, r.workspace_name FROM workspaces r
                     JOIN workspace_log p USING (copy_id)
                     WHERE r.account_id = $1 AND r.copy_id = ANY($2)
                     AND r.workspace_name IS NOT NULL AND p.counter = 1 AND NOT r.deleted",
                    &[&session.account, &copies],
                )?;
                let devices = tx.query(
                    "SELECT id, hostname FROM devices WHERE account_id = $1 AND id = ANY($2) AND hostname IS NOT NULL",
                    &[&session.account, &devices],
                )?;
                let read = |rows: Vec<postgres::Row>| -> Result<std::collections::BTreeMap<UuidV4, String>> {
                    rows.into_iter().map(|row| {
                        let id = row.try_get::<_, &str>(0)?.parse().map_err(|_| Error::CorruptData)?;
                        Ok((id, row.try_get(1)?))
                    }).collect()
                };
                Ok(Some(Labels {
                    copies: read(copies)?,
                    devices: read(devices)?,
                }))
            }
            LabelRequest::Update {
                device,
                hostname,
                workspace,
                ..
            } => {
                let mut tx = self.write()?;
                authorize(&mut tx, session, scope, namespace)?;
                if uuid_text(*device) != session.device {
                    return Err(Error::Denied);
                }
                if let Some((copy, name)) = workspace {
                    let copy = uuid_text(*copy);
                    if tx.execute(
                        "UPDATE workspaces r SET workspace_name = $1
                         WHERE r.account_id = $2 AND r.creator_id = $3 AND r.copy_id = $4
                         AND EXISTS (SELECT 1 FROM workspace_log g WHERE g.genesis_id = r.copy_id)
                         AND NOT r.deleted
                         AND NOT EXISTS (SELECT 1 FROM restarts s WHERE s.successor_id = r.copy_id AND s.cancelled)
                         AND NOT EXISTS (SELECT 1 FROM restarts c WHERE c.old_copy_id = r.copy_id AND c.entry_hash IS NOT NULL)",
                        &[name, &session.account, &session.device, &copy],
                    )? != 1 {
                        return Err(Error::Denied);
                    }
                }
                if let Some(hostname) = hostname {
                    tx.execute(
                        "UPDATE devices SET hostname = $1 WHERE account_id = $2 AND id = $3 AND hostname IS DISTINCT FROM $1",
                        &[hostname, &session.account, &session.device],
                    )?;
                }
                tx.commit()?;
                Ok(None)
            }
        }
    }
}

fn uuid_text(id: UuidV4) -> String {
    Uuid::from_bytes(*id.as_bytes()).to_string()
}
