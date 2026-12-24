use std::path::Path;

use situate_sync_protocol::{
    AccountScope, CopyCatalogRequest, CopyCatalogState, Id, Scope, SessionIdentity, UuidV4,
};
use tauri::Manager;

use super::*;
use crate::sync_account::{
    Service,
    management::{ManagementSelection, ManagementState, lookup_chooser_deletion},
    management_ipc::{
        Failure,
        native::{Sessions, Target, checked_records, drive, to_uuid},
    },
    portable::private_data_root,
};

const PAGE_SIZE: u8 = 32;

impl Owner {
    fn identity(self) -> Result<SessionIdentity, Failure> {
        Ok(SessionIdentity {
            account: uuid(self.account)?,
            device: uuid(self.device)?,
        })
    }
}

fn uuid(id: Uuid) -> Result<UuidV4, Failure> {
    UuidV4::from_bytes(*id.as_bytes()).map_err(|_| Failure::InvalidIntent)
}

pub(super) async fn dispatch(
    app: tauri::AppHandle,
    window: &str,
    request: Request,
) -> Result<Reply, Failure> {
    let check = || crate::workspaces::is_sync_chooser(&app, window);
    let recheck = || {
        if check() {
            Ok(())
        } else {
            Err(Failure::Inactive)
        }
    };
    recheck()?;
    let service = app.state::<Service>();
    let namespace = service
        .local_http()
        .filter(|http| http.is_https())
        .ok_or(Failure::Unavailable)?
        .service_namespace();
    let data = app
        .path()
        .app_local_data_dir()
        .map_err(|_| Failure::Storage)?;
    if !crate::sync_pilot::preference(&data, None).map_err(|_| Failure::Storage)? {
        return Err(Failure::Unavailable);
    }
    let data = private_data_root(&data).map_err(|_| Failure::Storage)?;
    let records = |email: &str| checked_records(&service, &data, email, &check);
    let reply = match request {
        Request::Catalog {
            email,
            after,
            owner,
        } => {
            let (records, identity) = records(&email)?.select_session(namespace).await?;
            if owner
                .map(Owner::identity)
                .transpose()?
                .is_some_and(|expected| identity != expected)
                || (after.is_some() && owner.is_none())
            {
                return Err(Failure::InvalidIntent);
            }
            let request = CopyCatalogRequest::new(
                AccountScope {
                    service: namespace,
                    account: identity.account,
                },
                after.map(uuid).transpose()?,
                PAGE_SIZE,
            )
            .map_err(|_| Failure::InvalidIntent)?;
            let page = records.list_copies(request).await?;
            let next = if page.rows.len() == usize::from(PAGE_SIZE) {
                page.rows.last().map(|row| to_uuid(row.copy))
            } else {
                None
            };
            let copies: Vec<_> = page
                .rows
                .into_iter()
                .filter_map(|row| match row.state {
                    CopyCatalogState::Active { .. } => Some(to_uuid(row.copy)),
                    CopyCatalogState::Superseded { .. } => None,
                })
                .collect();
            let names = records.names_for(identity, &copies, &[]).await;
            Reply::Account(CatalogReply::Catalog {
                owner: Owner {
                    account: to_uuid(identity.account),
                    device: to_uuid(identity.device),
                },
                copies,
                names,
                next,
            })
        }
        Request::CheckDeletion { email, owner } => {
            let recovery = lookup_chooser_deletion(
                records(&email)?,
                &data,
                namespace,
                owner.identity()?,
                None,
            )
            .await?;
            Reply::Account(match recovery {
                Some((copy, state)) => CatalogReply::Deletion {
                    copy_id: to_uuid(copy),
                    outcome: state.into(),
                },
                None => CatalogReply::NoPendingDeletion,
            })
        }
        Request::AcknowledgeDeletion {
            email,
            owner,
            operation_id,
        } => {
            let recovery = lookup_chooser_deletion(
                records(&email)?,
                &data,
                namespace,
                owner.identity()?,
                None,
            )
            .await?;
            Reply::Management(
                acknowledge(
                    &data,
                    recovery.map(|(_, state)| state),
                    operation_id,
                    &recheck,
                )
                .await?,
            )
        }
        Request::Manage {
            owner,
            copy_id,
            request,
        } => {
            let owner = owner.identity()?;
            let copy = uuid(copy_id)?;
            if let management::Request::Lookup { email }
            | management::Request::Acknowledge { email, .. } = &request
                && let Some((_, state)) =
                    lookup_chooser_deletion(records(email)?, &data, namespace, owner, Some(copy))
                        .await?
            {
                recheck()?;
                return match request {
                    management::Request::Acknowledge { operation_id, .. } => {
                        acknowledge(&data, Some(state), operation_id, &recheck).await
                    }
                    _ => Ok(state.into()),
                }
                .map(Reply::Management);
            }
            let selection = ManagementSelection::new(
                Scope {
                    service: namespace,
                    account: owner.account,
                    copy,
                },
                owner.device,
            );
            let target = Target::chooser(&data, window, selection, &recheck);
            Reply::Management(drive(&service, &app.state::<Sessions>(), target, request).await?)
        }
    };
    recheck()?;
    Ok(reply)
}

async fn acknowledge(
    data: &Path,
    recovered: Option<ManagementState>,
    operation: Id,
    recheck: &impl Fn() -> Result<(), Failure>,
) -> Result<management::Reply, Failure> {
    let Some(ManagementState::Resolved(receipt)) = recovered else {
        return Err(Failure::Unconfirmed);
    };
    if receipt.operation().operation != operation {
        return Err(Failure::InvalidIntent);
    }
    recheck()?;
    receipt.acknowledge(data).await?;
    Ok(management::Reply::Acknowledged)
}
