use std::{path::Path, sync::Arc};

use reqwest::StatusCode;
use serde::Deserialize;
use serde_json::json;
use situate_sync_protocol::{AccountScope, CopyCatalogRequest, CopyCatalogState, SessionIdentity};
use tokio::sync::Mutex;
use uuid::Uuid;

use super::{Action, Reply};
use crate::sync_account::{
    Reason,
    client::{Client, Vault, is_hex},
    records::{RecordError, account_deletion::DeletionRequest},
};

const PAGE_SIZE: u8 = 128;
const MAX_CATALOG_ROWS: usize = 8192;

#[derive(Default)]
pub(in crate::sync_account) struct Flow(Mutex<Option<Selection>>);

#[derive(PartialEq)]
pub(in crate::sync_account) struct Origin {
    pub(in crate::sync_account) window: String,
    pub(in crate::sync_account) generation: Option<crate::workspaces::SessionGeneration>,
}

struct Selection {
    flow: Uuid,
    origin: Origin,
    email: String,
    owner: SessionIdentity,
    binding: [u8; 32],
    step: Step,
}

enum Step {
    Review,
    Code(String),
    Verified(String),
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CodeResponse {
    challenge_id: String,
}

impl Flow {
    pub(in crate::sync_account) async fn perform(
        &self,
        client: &Client,
        data: &Path,
        vault: Arc<dyn Vault>,
        origin: Origin,
        allowed: &(dyn Fn() -> bool + Sync),
        request: Action,
    ) -> Result<Reply, Reason> {
        let mut slot = if matches!(request, Action::Cancel { .. }) {
            self.0.lock().await
        } else {
            self.0.try_lock().map_err(|_| Reason::Busy)?
        };
        let service = client.http.service_namespace();
        let flow = match request {
            Action::Review { email } => {
                if !allowed() {
                    return Err(Reason::Unavailable);
                }
                let (records, owner) = client
                    .records(data, vault, &email)?
                    .with_dispatch_check(allowed)
                    .map_err(record_failure)?
                    .select_session(service)
                    .await
                    .map_err(record_failure)?;
                let binding = records.bearer_binding().await.map_err(record_failure)?;
                let scope = AccountScope {
                    service,
                    account: owner.account,
                };
                let mut copies = Vec::new();
                let mut after = None;
                for _ in 0..=MAX_CATALOG_ROWS / usize::from(PAGE_SIZE) {
                    let input = CopyCatalogRequest::new(scope, after, PAGE_SIZE)
                        .map_err(|_| Reason::InvalidInput)?;
                    let page = records.list_copies(input).await.map_err(record_failure)?;
                    let end = page.rows.len() < usize::from(PAGE_SIZE);
                    after = page.rows.last().map(|row| row.copy);
                    copies.extend(page.rows.into_iter().filter_map(|row| {
                        matches!(row.state, CopyCatalogState::Active { .. })
                            .then(|| Uuid::from_bytes(*row.copy.as_bytes()))
                    }));
                    if end {
                        let names = records
                            .display_names(owner, &copies, &[])
                            .await
                            .unwrap_or_default();
                        let flow = Uuid::new_v4();
                        *slot = Some(Selection {
                            flow,
                            origin,
                            email,
                            owner,
                            binding,
                            step: Step::Review,
                        });
                        return Ok(Reply::Review {
                            flow,
                            account: Uuid::from_bytes(*owner.account.as_bytes()),
                            device: Uuid::from_bytes(*owner.device.as_bytes()),
                            copies,
                            names,
                        });
                    }
                }
                return Err(Reason::InvalidResponse);
            }
            Action::Cancel { flow } => {
                if slot
                    .as_ref()
                    .is_some_and(|s| s.flow == flow && s.origin == origin)
                {
                    *slot = None;
                }
                return Ok(Reply::Cancelled);
            }
            Action::SendCode { flow }
            | Action::VerifyCode { flow, .. }
            | Action::Confirm { flow } => flow,
        };
        let selection = slot
            .as_ref()
            .filter(|s| s.flow == flow && s.origin == origin)
            .ok_or(Reason::Expired)?;
        if !matches!(
            (&request, &selection.step),
            (Action::SendCode { .. }, Step::Review)
                | (Action::VerifyCode { .. }, Step::Code(_))
                | (Action::Confirm { .. }, Step::Verified(_))
        ) {
            return Err(Reason::InvalidInput);
        }
        // Once confirmation starts, a second request cannot reuse this flow, even after interruption.
        let mut final_selection =
            matches!(request, Action::Confirm { .. }).then(|| slot.take().expect("selected flow"));
        let selection = final_selection
            .as_mut()
            .or(slot.as_mut())
            .expect("selected flow");
        if !allowed() {
            return Err(Reason::Unavailable);
        }
        let (records, owner) = client
            .records(data, vault.clone(), &selection.email)?
            .with_dispatch_check(allowed)
            .map_err(record_failure)?
            .select_session(service)
            .await
            .map_err(record_failure)?;
        if owner != selection.owner
            || records.bearer_binding().await.map_err(record_failure)? != selection.binding
        {
            *slot = None;
            return Err(Reason::SessionExpired);
        }
        let account_id = Uuid::from_bytes(*owner.account.as_bytes());
        match (request, &selection.step) {
            (Action::SendCode { .. }, Step::Review) => {
                let (bytes, _) = records
                    .account_deletion(DeletionRequest::EmailCode, json!({"accountId": account_id}))
                    .await?;
                let response: CodeResponse =
                    serde_json::from_slice(&bytes).map_err(|_| Reason::InvalidResponse)?;
                if !is_hex(&response.challenge_id, 64) {
                    return Err(Reason::InvalidResponse);
                }
                selection.step = Step::Code(response.challenge_id);
                Ok(Reply::CodeSent)
            }
            (Action::VerifyCode { code, .. }, Step::Code(challenge)) => {
                if code.len() != 6 || !code.bytes().all(|byte| byte.is_ascii_digit()) {
                    return Err(Reason::InvalidInput);
                }
                records
                    .account_deletion(
                        DeletionRequest::VerifyCode,
                        json!({"accountId": account_id,
                    "challengeId": challenge, "code": code}),
                    )
                    .await?;
                selection.step = Step::Verified(challenge.clone());
                Ok(Reply::Verified)
            }
            (Action::Confirm { .. }, Step::Verified(challenge)) => {
                let request = json!({"accountId": account_id, "challengeId": challenge});
                let (_, credential_cleanup_pending) = records
                    .account_deletion(DeletionRequest::Confirm, request)
                    .await?;
                drop(records);
                let scope = AccountScope {
                    service,
                    account: owner.account,
                };
                let profile = data.to_owned();
                // Losing the local observation does not undo the confirmed server deletion.
                let _ = tokio::task::spawn_blocking(move || {
                    super::proof::record(&*vault, &profile, scope)
                })
                .await;
                let metadata_cleanup_pending =
                    client.forget_saved_account(data, &selection.email).is_err();
                Ok(Reply::Deleted {
                    credential_cleanup_pending: credential_cleanup_pending
                        || metadata_cleanup_pending,
                })
            }
            _ => Err(Reason::InvalidInput),
        }
    }
}

fn record_failure(error: RecordError) -> Reason {
    match error {
        RecordError::Busy => Reason::Busy,
        RecordError::SessionExpired | RecordError::Rejected(StatusCode::UNAUTHORIZED) => {
            Reason::SessionExpired
        }
        RecordError::LocalStorage
        | RecordError::SessionReadTimeout
        | RecordError::SessionRetirementFailed => Reason::Storage,
        _ => Reason::RequestFailed,
    }
}
