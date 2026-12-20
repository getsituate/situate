use std::sync::{Arc, Mutex};

use serde::Serialize;
use situate_core::{
    content::sync_conflicts::review::{self, Reviews},
    sync_reconciliation::OwnerStates,
};
use tauri::{AppHandle, Emitter, Runtime, WebviewWindow};
use uuid::Uuid;

use super::super::{Integrated, Reconciliation, recheck_binding};
use super::{Phase, Task, admits, current_task};

const EVENT: &str = "sync-conflict-offer-changed";
const STALE: &str = "native.workspace.session.inactive";

#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
enum Kind {
    Text,
    Binary,
    Plugin,
}

#[derive(Clone, Serialize)]
struct Summary {
    id: String,
    kind: Kind,
    name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    context: Option<String>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct OfferReply {
    binding_id: Uuid,
    token: Uuid,
    items: Vec<Summary>,
}

#[derive(Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
enum Side {
    Plugin {
        revision: String,
        version: Option<String>,
    },
    Text {
        path: String,
        text: String,
    },
    Binary {
        path: String,
        byte_length: usize,
        revision: String,
    },
    Absent,
    Unproven,
    PreviewUnavailable {
        path: String,
        byte_length: usize,
    },
}

impl From<review::Side> for Side {
    fn from(side: review::Side) -> Self {
        match side {
            review::Side::Text { path, text } => Self::Text { path, text },
            review::Side::Binary {
                path,
                byte_length,
                revision,
            } => Self::Binary {
                path,
                byte_length,
                revision: revision.to_string(),
            },
            review::Side::Absent => Self::Absent,
            review::Side::Unproven => Self::Unproven,
            review::Side::PreviewUnavailable { path, byte_length } => {
                Self::PreviewUnavailable { path, byte_length }
            }
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Comparison {
    binding_id: Uuid,
    token: Uuid,
    item_id: String,
    local: Side,
    incoming: Side,
    #[serde(skip_serializing_if = "Option::is_none")]
    source: Option<SourceSummary>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SourceSummary {
    changed_paths: Vec<String>,
    changed_count: usize,
}

#[derive(PartialEq, Eq)]
struct InputsKey {
    base: Option<Integrated>,
    local: OwnerStates,
    incoming: Integrated,
}

struct Inputs {
    workspace: Box<Reconciliation>,
    reviews: Option<Reviews>,
}

pub(super) struct Offer {
    reply: OfferReply,
    key: InputsKey,
    inputs: Mutex<Inputs>,
}

impl Offer {
    pub(super) fn stage(task: &Task, workspace: Box<Reconciliation>) -> Option<Arc<Self>> {
        let key = InputsKey {
            base: workspace.base,
            local: workspace.local_domains,
            incoming: workspace.incoming_head,
        };
        if let Some(previous) = task
            .state
            .lock()
            .ok()?
            .offer
            .as_ref()
            .filter(|previous| previous.key == key)
        {
            return Some(Arc::clone(previous));
        }
        let (reviews, items) = if let Some(source) = &workspace.source_conflict {
            (
                None,
                vec![Summary {
                    id: "0".into(),
                    kind: Kind::Plugin,
                    name: source.local.plugin_id.clone(),
                    context: None,
                }],
            )
        } else {
            let reviews = Reviews::plan(
                &workspace.local_history,
                workspace.local_capture.snapshot.git.roots().active,
                workspace.incoming.git.history.files(),
            )
            .ok()?;
            if reviews.items().is_empty() {
                return None;
            }
            let items = reviews
                .items()
                .iter()
                .enumerate()
                .map(|(index, item)| {
                    let (context, name) = item
                        .path()
                        .rsplit_once('/')
                        .map_or((None, item.path()), |(parent, name)| {
                            (Some(parent.to_owned()), name)
                        });
                    Summary {
                        id: index.to_string(),
                        kind: match item.kind() {
                            review::Kind::Text => Kind::Text,
                            review::Kind::Binary => Kind::Binary,
                        },
                        name: name.to_owned(),
                        context,
                    }
                })
                .collect();
            (Some(reviews), items)
        };
        Some(Arc::new(Self {
            reply: OfferReply {
                binding_id: task.binding.id(),
                token: Uuid::new_v4(),
                items,
            },
            key,
            inputs: Mutex::new(Inputs { workspace, reviews }),
        }))
    }

    fn read(&self, token: Uuid, item_id: &str) -> Result<Comparison, &'static str> {
        let index = item_index(&self.reply, token, item_id).ok_or(STALE)?;
        let inputs = self.inputs.try_lock().map_err(|_| "native.unavailable")?;
        if let Some(source) = &inputs.workspace.source_conflict {
            return Ok(Comparison {
                binding_id: self.reply.binding_id,
                token,
                item_id: item_id.to_owned(),
                local: Side::Plugin {
                    revision: source.local.revision.clone(),
                    version: source.local_version.clone(),
                },
                incoming: Side::Plugin {
                    revision: source.incoming.revision.clone(),
                    version: source.incoming_version.clone(),
                },
                source: Some(SourceSummary {
                    changed_paths: source.changed_paths.clone(),
                    changed_count: source.changed_count,
                }),
            });
        }
        let (local, incoming) = inputs
            .reviews
            .as_ref()
            .ok_or(STALE)?
            .read(
                &inputs.workspace.local_history,
                inputs.workspace.incoming.git.history.files(),
                index,
            )
            .map_err(|_| "native.unavailable")?;
        Ok(Comparison {
            binding_id: self.reply.binding_id,
            token,
            item_id: item_id.to_owned(),
            local: local.into(),
            incoming: incoming.into(),
            source: None,
        })
    }
}

fn item_index(offer: &OfferReply, token: Uuid, item: &str) -> Option<usize> {
    (offer.token == token).then_some(())?;
    offer
        .items
        .iter()
        .position(|candidate| candidate.id == item)
}

#[derive(Clone, Serialize)]
struct Changed<'a> {
    scope: &'a str,
}

pub(super) fn emit<R: Runtime>(app: &AppHandle<R>, task: &Task) {
    if !task.cancel.is_cancelled() {
        let _ = app.emit_to(task.window.as_str(), EVENT, Changed { scope: &task.scope });
    }
}

fn current<R: Runtime>(app: &AppHandle<R>, window: &str, scope: &str) -> Option<Arc<Offer>> {
    let task = current_task(app, scope)?;
    if task.window != window || recheck_binding(&task.binding).is_err() || !admits(app, &task, true)
    {
        return None;
    }
    let state = task.state.lock().ok()?;
    if state.status.phase != Phase::ReconciliationRequired || state.interrupted {
        return None;
    }
    state.offer.clone()
}

#[tauri::command]
pub(crate) async fn workspace_sync_conflict_offer(
    app: AppHandle,
    window: WebviewWindow,
    scope: String,
) -> Result<Option<OfferReply>, String> {
    let window = window.label().to_owned();
    tauri::async_runtime::spawn_blocking(move || {
        current(&app, &window, &scope).map(|offer| offer.reply.clone())
    })
    .await
    .map_err(|_| "native.unavailable".into())
}

#[tauri::command]
pub(crate) async fn workspace_sync_conflict_compare(
    app: AppHandle,
    window: WebviewWindow,
    scope: String,
    token: Uuid,
    item_id: String,
) -> Result<Comparison, String> {
    let window = window.label().to_owned();
    tauri::async_runtime::spawn_blocking(move || {
        let offer = current(&app, &window, &scope).ok_or(STALE)?;
        let result = offer.read(token, &item_id)?;
        if !current(&app, &window, &scope).is_some_and(|latest| Arc::ptr_eq(&offer, &latest)) {
            return Err(STALE.into());
        }
        Ok(result)
    })
    .await
    .map_err(|_| "native.unavailable")?
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum SourceSide {
    Local,
    Incoming,
}

#[tauri::command]
pub(crate) async fn workspace_sync_choose_source(
    app: AppHandle,
    window: WebviewWindow,
    scope: String,
    token: Uuid,
    item_id: String,
    side: SourceSide,
) -> Result<(), String> {
    let window = window.label().to_owned();
    let result = tauri::async_runtime::spawn_blocking(move || {
        let task = current_task(&app, &scope).ok_or(STALE)?;
        let offer = current(&app, &window, &scope).ok_or(STALE)?;
        item_index(&offer.reply, token, &item_id).ok_or(STALE)?;
        let selected = {
            let inputs = offer.inputs.try_lock().map_err(|_| STALE)?;
            let source = inputs.workspace.source_conflict.as_ref().ok_or(STALE)?;
            match side {
                SourceSide::Local => source.local.clone(),
                SourceSide::Incoming => source.incoming.clone(),
            }
        };
        let choice = super::super::SourceSelection {
            base: offer.key.base.ok_or(STALE)?,
            local: offer.key.local,
            incoming: offer.key.incoming,
            selected,
        };
        let (send, receive) = tokio::sync::oneshot::channel();
        let status =
            crate::workspaces::with_authorized_control(&app, &window, &task.authorization, || {
                task.authorization.check_sync_capture_open()?;
                let mut state = task.state.lock().map_err(|_| STALE)?;
                if state.status.phase != Phase::ReconciliationRequired
                    || state.interrupted
                    || state.paused
                    || !state
                        .offer
                        .as_ref()
                        .is_some_and(|active| Arc::ptr_eq(active, &offer))
                {
                    return Err(STALE.into());
                }
                let status = state.request(false, false).ok_or(STALE)?;
                state.choice = Some((choice, send));
                Ok(status)
            })?;
        super::emit(&app, &task, status);
        task.wake.notify_one();
        Ok::<_, String>((receive, task.cancel.clone()))
    })
    .await
    .map_err(|_| STALE)??;
    tokio::select! {
        reply = result.0 => reply.ok().filter(|ok| *ok).map(|_| ()).ok_or_else(|| STALE.into()),
        _ = result.1.cancelled() => Err(STALE.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_item_id_is_meaningless_outside_the_exact_offer() {
        let token = Uuid::new_v4();
        let summary = Summary {
            id: "0".into(),
            kind: Kind::Text,
            name: "Garden.md".into(),
            context: Some("notes".into()),
        };
        let offer = OfferReply {
            binding_id: Uuid::new_v4(),
            token,
            items: vec![summary],
        };
        assert_eq!(item_index(&offer, token, "0"), Some(0));
        assert!(item_index(&offer, Uuid::new_v4(), "0").is_none());
        assert!(item_index(&offer, token, "notes/Garden.md").is_none());
        let value = serde_json::to_value(&offer).unwrap();
        assert_eq!(
            value["items"][0],
            serde_json::json!({"id":"0", "kind":"text", "name":"Garden.md", "context":"notes"})
        );
        assert_eq!(
            serde_json::to_value(Side::PreviewUnavailable {
                path: "notes/Garden.md".into(),
                byte_length: 222
            })
            .unwrap(),
            serde_json::json!({"kind":"previewUnavailable", "path":"notes/Garden.md", "byteLength":222})
        );
    }
}
