use situate_sync_protocol::{LabelRequest, Labels, UuidV4};
use uuid::Uuid;

use crate::{Error, Result, Session, Store, V1AccountScope, reservations::authorize};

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
                    "SELECT r.copy_id, n.name FROM v1_reservations r
                     JOIN v1_workspace_names n USING (copy_id)
                     JOIN v1_first_publications p USING (copy_id)
                     WHERE r.account_id = $1 AND r.copy_id = ANY($2)
                     AND p.rejection IS NULL AND NOT EXISTS (SELECT 1 FROM v1_deleted_copies d WHERE d.copy_id = r.copy_id)",
                    &[&session.account, &copies],
                )?;
                let devices = tx.query(
                    "SELECT device_id, hostname FROM v1_device_hostnames WHERE account_id = $1 AND device_id = ANY($2)",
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
                        "INSERT INTO v1_workspace_names (copy_id, name)
                         SELECT r.copy_id, $1 FROM v1_reservations r
                         WHERE r.account_id = $2 AND r.creator_id = $3 AND r.copy_id = $4
                         AND EXISTS (SELECT 1 FROM v1_genesis g WHERE g.copy_id = r.copy_id)
                         AND NOT EXISTS (SELECT 1 FROM v1_deleted_copies d WHERE d.copy_id = r.copy_id)
                         AND NOT EXISTS (SELECT 1 FROM v1_restarts s WHERE s.successor_id = r.copy_id AND s.cancelled)
                         AND NOT EXISTS (SELECT 1 FROM v1_restart_cutovers c WHERE c.old_copy_id = r.copy_id AND c.rejection IS NULL)
                         AND NOT EXISTS (SELECT 1 FROM v1_device_fences f WHERE f.copy_id = r.copy_id AND f.device_id = r.creator_id)
                         ON CONFLICT (copy_id) DO UPDATE SET name = EXCLUDED.name",
                        &[name, &session.account, &session.device, &copy],
                    )? != 1 {
                        return Err(Error::Denied);
                    }
                }
                if let Some(hostname) = hostname {
                    tx.execute(
                        "INSERT INTO v1_device_hostnames (account_id, device_id, hostname) VALUES ($2, $3, $1)
                         ON CONFLICT (account_id, device_id) DO UPDATE SET hostname = EXCLUDED.hostname
                         WHERE v1_device_hostnames.hostname IS DISTINCT FROM EXCLUDED.hostname",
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
