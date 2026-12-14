use crate::{
    ai_storage::Storage,
    content::{self, ContentStore, WorkspaceContext},
    conversation_runtime::{ContentReference, Runtime},
    conversation_store::Development,
    onboarding,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};
use uuid::Uuid;

const FILE: &str = "first-day.json";
const MAX_BYTES: u64 = 128 * 1024;
pub(crate) const MAX_CONTEXT: usize = 16 * 1024;
const INVALID: &str = "native.onboarding.storage.invalid";
const FAILED: &str = "native.onboarding.storage.failed";
const CONFLICT: &str = "native.onboarding.storage.conflict";
const DURABILITY: &str = "native.onboarding.storage.durability";
const TOO_LARGE: &str = "native.onboarding.storage.tooLarge";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Stage {
    #[default]
    Access,
    Overview,
    Plugins,
    About,
    Complete,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize)]
pub enum Suggestion {
    #[serde(rename = "workingMethod")]
    WorkingMethod,
    #[serde(rename = "captureTask")]
    CaptureTask,
    #[serde(rename = "taskView")]
    TaskView,
    #[serde(rename = "plugins")]
    Plugins,
    #[serde(rename = "theme")]
    Theme,
    #[serde(rename = "email")]
    Email,
    #[serde(rename = "documents")]
    Documents,
    #[serde(rename = "notes")]
    Notes,
    #[serde(rename = "week")]
    Week,
}

impl Suggestion {
    fn develops_plugin(self) -> bool {
        matches!(self, Self::Plugins | Self::Theme | Self::TaskView)
    }
}

// A persisted ID can come from another app version; commands accept only known suggestions.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize)]
#[serde(untagged)]
enum SuggestionId {
    Known(Suggestion),
    Unknown(String),
}

impl SuggestionId {
    fn known(&self) -> Option<Suggestion> {
        match self {
            Self::Known(suggestion) => Some(*suggestion),
            Self::Unknown(_) => None,
        }
    }
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Record {
    pub stage: Stage,
    pub context: String,
    pub show_suggestions: bool,
    started: BTreeMap<SuggestionId, Uuid>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    dismissed: BTreeSet<SuggestionId>,
    #[serde(flatten)]
    extra: BTreeMap<String, serde_json::Value>,
}

#[derive(Deserialize, Serialize)]
struct Envelope {
    version: u8,
    revision: Uuid,
    record: Record,
    pending: BTreeMap<SuggestionId, Uuid>,
    #[serde(flatten)]
    extra: BTreeMap<String, serde_json::Value>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    pub record: Option<Record>,
    pub revision: Option<Uuid>,
    pub verified: bool,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", deny_unknown_fields)]
pub enum Action {
    Verified,
    Navigate { stage: Stage },
    Context { context: String },
    Complete { context: String },
    ShowSuggestions { visible: bool },
    DismissSuggestion { suggestion: Suggestion },
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Started {
    pub snapshot: Snapshot,
    pub conversation_id: Uuid,
}

pub fn initial_record_json() -> Result<String, String> {
    let initial = Envelope {
        version: 1,
        revision: Uuid::new_v4(),
        record: Record {
            stage: Stage::Access,
            context: String::new(),
            show_suggestions: true,
            started: BTreeMap::new(),
            dismissed: BTreeSet::new(),
            extra: BTreeMap::new(),
        },
        pending: BTreeMap::new(),
        extra: BTreeMap::new(),
    };
    serde_json::to_string(&initial).map_err(|_| INVALID.into())
}

pub(crate) fn initialize_marker(marker: &cap_std::fs::Dir) -> std::io::Result<()> {
    use cap_fs_ext::{FollowSymlinks, OpenOptionsFollowExt};
    use std::io::Write;

    let json = initial_record_json().map_err(std::io::Error::other)?;
    let mut options = cap_std::fs::OpenOptions::new();
    options
        .write(true)
        .create_new(true)
        .follow(FollowSymlinks::No);
    situate_host::fs::private_file_options(&mut options);
    let mut file = marker.open_with(FILE, &options)?;
    file.write_all(json.as_bytes())?;
    file.sync_all()
}

pub struct FirstDay<'a>(pub &'a Storage);

impl FirstDay<'_> {
    fn read(&self) -> Result<Option<Envelope>, String> {
        self.0
            .read_named(FILE, MAX_BYTES)
            .map_err(|_| FAILED)?
            .map(|bytes| {
                let raw: serde_json::Value = serde_json::from_slice(&bytes).map_err(|_| INVALID)?;
                if raw["version"].as_u64().is_some_and(|version| version != 1) {
                    return Err("native.onboarding.storage.unsupported".into());
                }
                let state: Envelope = serde_json::from_slice(&bytes).map_err(|_| INVALID)?;
                if state.version != 1
                    || state.record.context.len() > MAX_CONTEXT
                    || state
                        .pending
                        .keys()
                        .any(|id| state.record.started.contains_key(id))
                    || (state.record.stage != Stage::Complete
                        && !(state.pending.is_empty()
                            && state.record.started.is_empty()
                            && state.record.dismissed.is_empty()))
                {
                    return Err(INVALID.into());
                }
                Ok(state)
            })
            .transpose()
    }

    fn write(&self, state: &mut Envelope) -> Result<(), String> {
        state.revision = Uuid::new_v4();
        let bytes = serde_json::to_vec(state).map_err(|_| INVALID)?;
        if bytes.len() as u64 > MAX_BYTES {
            return Err(TOO_LARGE.into());
        }
        if !self
            .0
            .replace(FILE, &format!("first-day-{}.tmp", Uuid::new_v4()), &bytes)
            .map_err(|_| FAILED)?
        {
            return Err(DURABILITY.into());
        }
        Ok(())
    }

    fn effective_stage(&self, state: &Envelope) -> Result<Stage, String> {
        let legacy = onboarding::load(self.0)?.ok_or(INVALID)?;
        Ok(
            if legacy.entered || legacy.step == onboarding::Step::Complete {
                Stage::Complete
            } else {
                state.record.stage
            },
        )
    }

    pub fn stage(&self) -> Result<Option<Stage>, String> {
        self.read()?
            .as_ref()
            .map(|state| self.effective_stage(state))
            .transpose()
    }

    pub fn has_workspace_context_seed(&self) -> Result<bool, String> {
        let Some(state) = self.read()? else {
            return Ok(false);
        };
        Ok(!state.record.context.is_empty() && self.effective_stage(&state)? == Stage::Complete)
    }

    pub fn migrate_workspace_context(
        &self,
        root: &Path,
        store: &mut ContentStore,
    ) -> Result<(), String> {
        let path = content::workspace_context_path(root).ok_or(FAILED)?;
        let _lock = onboarding::lock(self.0)?;
        let Some(mut state) = self.read()? else {
            return Ok(());
        };
        if self.effective_stage(&state)? != Stage::Complete || state.record.context.is_empty() {
            return Ok(());
        }
        let source = &state.record.context;
        match content::read_workspace_context(root, &path, MAX_CONTEXT as u64)
            .map_err(|error| error.to_string())?
        {
            WorkspaceContext::Text(_) | WorkspaceContext::Oversized => {
                store
                    .record_external_changes()
                    .map_err(|error| error.to_string())?;
            }
            WorkspaceContext::Missing => {
                store
                    .seed_workspace_context(&path, source)
                    .map_err(|error| error.to_string())?;
            }
        }
        state.record.stage = Stage::Complete;
        state.record.context.clear();
        self.write(&mut state)
    }

    pub fn context_for_conversation(
        &self,
        conversation: &str,
        developing: bool,
        root: Option<&Path>,
    ) -> Result<Option<String>, String> {
        let state = self.read()?;
        if let Some(state) = &state
            && self.effective_stage(state)? != Stage::Complete
        {
            return Ok(None);
        }
        let development = developing
            || self
                .0
                .read_conversation_metadata(conversation)?
                .is_some_and(|metadata| metadata.development.is_some());
        if development {
            let id = Uuid::parse_str(conversation).ok();
            let first_step = state.as_ref().is_some_and(|state| {
                state
                    .record
                    .started
                    .iter()
                    .chain(&state.pending)
                    .any(|(suggestion, draft)| {
                        Some(*draft) == id
                            && suggestion.known().is_some_and(Suggestion::develops_plugin)
                    })
            });
            if !first_step {
                return Ok(None);
            }
        }
        if let Some(root) = root
            && let Some(path) = content::workspace_context_path(root)
        {
            match content::read_workspace_context(root, &path, MAX_CONTEXT as u64)
                .map_err(|error| error.to_string())?
            {
                WorkspaceContext::Text(text) => {
                    return Ok((!text.trim().is_empty()).then_some(text));
                }
                WorkspaceContext::Oversized => return Ok(None),
                WorkspaceContext::Missing => {}
            }
        }
        Ok(state
            .map(|state| state.record.context)
            .filter(|text| !text.trim().is_empty()))
    }

    pub fn load(&self, verified: bool) -> Result<Snapshot, String> {
        let Some(mut state) = self.read()? else {
            return Ok(Snapshot {
                record: None,
                revision: None,
                verified: false,
            });
        };
        let legacy = onboarding::load(self.0)?.ok_or(INVALID)?;
        let projection_pending = !legacy.entered
            && legacy.step != onboarding::Step::Complete
            && state.record.stage == Stage::Complete;
        if projection_pending || state.pending.keys().any(|id| id.known().is_some()) {
            let _lock = onboarding::lock(self.0)?;
            state = self.read()?.ok_or(INVALID)?;
            if state.record.stage == Stage::Complete {
                self.project_completion()?;
                self.reconcile_suggestions(&mut state)?;
            }
        }
        state.record.stage = self.effective_stage(&state)?;
        Ok(snapshot(state, verified))
    }

    fn project_completion(&self) -> Result<(), String> {
        // Make the completion decision durable before releasing the legacy gate.
        if !self.0.sync_directory() {
            return Err(DURABILITY.into());
        }
        onboarding::mark_complete(self.0)
    }

    fn reconcile_suggestions(&self, state: &mut Envelope) -> Result<(), String> {
        let mut published = Vec::new();
        for (suggestion, id) in &state.pending {
            if suggestion.known().is_none() {
                continue;
            }
            let conversation = id.to_string();
            if self.0.read_conversation_metadata(&conversation)?.is_some() {
                self.0.confirm_conversation_creation(&conversation)?;
                published.push((suggestion.clone(), *id));
            }
        }
        if !published.is_empty() {
            for (suggestion, id) in published {
                state.pending.remove(&suggestion);
                state.record.started.insert(suggestion, id);
            }
            self.write(state)?;
        }
        Ok(())
    }

    pub fn update(
        &self,
        expected: Option<Uuid>,
        action: Action,
        verified: bool,
    ) -> Result<Snapshot, String> {
        let _lock = onboarding::lock(self.0)?;
        let mut state = self.read()?.ok_or(INVALID)?;
        if expected != Some(state.revision) {
            return Err(CONFLICT.into());
        }
        let stage = self.effective_stage(&state)?;
        if stage != Stage::Complete && !verified && !matches!(action, Action::Context { .. }) {
            return Err("onboarding.modelCheckFailed".into());
        }
        state.record.stage = stage;
        let completing = matches!(action, Action::Complete { .. });
        match action {
            Action::Verified
                if matches!(
                    stage,
                    Stage::Access | Stage::Overview | Stage::Plugins | Stage::About
                ) =>
            {
                if stage != Stage::Access {
                    return Ok(snapshot(state, verified));
                }
                state.record.stage = Stage::Overview;
            }
            Action::Navigate { stage: next }
                if matches!(
                    (stage, next),
                    (Stage::Overview, Stage::Plugins | Stage::About)
                        | (Stage::Plugins, Stage::Overview | Stage::About)
                        | (Stage::About, Stage::Plugins)
                ) =>
            {
                state.record.stage = next
            }
            Action::Context { context } if matches!(stage, Stage::About | Stage::Complete) => {
                state.record.context = checked_context(context)?;
            }
            Action::Complete { context } if stage == Stage::About => {
                state.record.context = checked_context(context)?;
                state.record.stage = Stage::Complete;
            }
            Action::ShowSuggestions { visible } if stage == Stage::Complete => {
                state.record.show_suggestions = visible
            }
            Action::DismissSuggestion { suggestion } if stage == Stage::Complete => {
                let suggestion = SuggestionId::Known(suggestion);
                if state.pending.contains_key(&suggestion) {
                    self.reconcile_suggestions(&mut state)?;
                }
                if state.record.started.contains_key(&suggestion)
                    || state.record.dismissed.contains(&suggestion)
                {
                    return Ok(snapshot(state, verified));
                }
                state.pending.remove(&suggestion);
                state.record.dismissed.insert(suggestion);
            }
            _ => return Err(INVALID.into()),
        }
        self.write(&mut state)?;
        if completing {
            self.project_completion()?;
        }
        Ok(snapshot(state, verified))
    }

    pub fn start_suggestion(
        &self,
        suggestion: Suggestion,
        title: &str,
        prompt: String,
    ) -> Result<Started, String> {
        self.start_suggestion_with_reference(suggestion, title, prompt, None)
    }

    pub fn start_suggestion_with_reference(
        &self,
        suggestion: Suggestion,
        title: &str,
        prompt: String,
        reference: Option<ContentReference>,
    ) -> Result<Started, String> {
        let _lock = onboarding::lock(self.0)?;
        let mut state = self.read()?.ok_or(INVALID)?;
        if self.effective_stage(&state)? != Stage::Complete {
            return Err("native.onboarding.storage.incomplete".into());
        }
        let suggestion_id = SuggestionId::Known(suggestion);
        if let Some(id) = state.record.started.get(&suggestion_id).copied() {
            if !self.0.sync_directory() {
                return Err(DURABILITY.into());
            }
            return Ok(Started {
                snapshot: snapshot(state, false),
                conversation_id: id,
            });
        }
        if !state.record.show_suggestions
            || matches!(suggestion, Suggestion::CaptureTask | Suggestion::Week)
            || state.record.dismissed.contains(&suggestion_id)
            || title.trim().is_empty()
            || title.len() > 512
            || prompt.trim().is_empty()
            || prompt.len() > MAX_CONTEXT
        {
            return Err(INVALID.into());
        }
        state.record.stage = Stage::Complete;
        self.project_completion()?;
        let id = match state.pending.get(&suggestion_id).copied() {
            Some(id) => id,
            None => {
                let id = Uuid::new_v4();
                state.pending.insert(suggestion_id.clone(), id);
                self.write(&mut state)?;
                id
            }
        };
        let conversation = id.to_string();
        // A retry adopts the existing draft, including edits made after publication.
        if self.0.read_conversation_metadata(&conversation)?.is_none() {
            self.0.create_conversation_with_draft(
                &conversation,
                title,
                prompt,
                Runtime {
                    draft_references: reference.into_iter().collect(),
                    ..Default::default()
                },
                suggestion.develops_plugin().then(|| Development {
                    version: Some(2),
                    plugin_id: String::new(),
                    origin_conversation_id: None,
                }),
                false,
            )?;
        }
        self.0.confirm_conversation_creation(&conversation)?;
        state.pending.remove(&suggestion_id);
        state.record.started.insert(suggestion_id, id);
        self.write(&mut state)?;
        Ok(Started {
            snapshot: snapshot(state, false),
            conversation_id: id,
        })
    }
}

fn checked_context(context: String) -> Result<String, String> {
    if context.len() > MAX_CONTEXT {
        return Err(TOO_LARGE.into());
    }
    Ok(context)
}

fn snapshot(mut state: Envelope, verified: bool) -> Snapshot {
    if state.record.stage != Stage::Complete && !verified {
        state.record.stage = Stage::Access;
    }
    Snapshot {
        record: Some(state.record),
        revision: Some(state.revision),
        verified,
    }
}

#[cfg(test)]
#[path = "first_day_tests.rs"]
mod tests;
