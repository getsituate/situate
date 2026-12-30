use super::*;
use crate::ai_storage::Storage;
use sha1collisiondetection::Sha1CD;
use std::{collections::HashMap, sync::Arc};

pub(super) const FILE: &str = "plugin-state.json";
const MAX_STATE: u64 = 64 * 1024;
const INVALID: &str = "native.plugins.stateInvalid";
const CONFLICT: &str = "native.plugins.stateConflict";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct State {
    pub(super) version: u32,
    pub(super) generation: String,
    pub(super) plugins: Vec<EnabledState>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) publication: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct EnabledState {
    pub(super) id: String,
    pub(super) enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) incarnation: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) revision: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct Summary {
    pub id: String,
    pub enabled: bool,
    pub manifest: Option<PluginManifest>,
    pub error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub revision: Option<String>,
    pub incarnation: Option<String>,
    #[serde(rename = "requiredAppVersion", skip_serializing_if = "Option::is_none")]
    pub required_app_version: Option<String>,
    #[serde(rename = "deviceSetupRequired")]
    pub device_setup_required: bool,
    #[serde(rename = "activationPending")]
    pub activation_pending: bool,
}

#[derive(Debug, Serialize)]
pub struct Listing {
    pub plugins: Vec<Summary>,
    pub revision: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct Skill {
    pub path: String,
    pub text: String,
}

pub fn skill_frontmatter(text: &str) -> (Option<String>, Option<String>) {
    let mut lines = text.trim_start_matches('\u{feff}').lines();
    if lines.next() != Some("---") {
        return (None, None);
    }
    let mut header = String::new();
    for line in lines {
        if line == "---" {
            let Ok(documents) = yaml_rust2::YamlLoader::load_from_str(&header) else {
                break;
            };
            if let [doc] = documents.as_slice() {
                let field = |key: &str, max| {
                    doc[key]
                        .as_str()
                        .map(str::trim)
                        .filter(|value| !value.is_empty() && value.chars().count() <= max)
                        .map(str::to_owned)
                };
                return (field("name", 64), field("description", 1024));
            }
            break;
        }
        header.push_str(line);
        header.push('\n');
    }
    (None, None)
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Sources {
    pub manifest: PluginManifest,
    pub service_entry: Option<String>,
    pub ui_entry: Option<String>,
    pub modules: std::collections::BTreeMap<String, String>,
    pub skills: Vec<Skill>,
}

pub(super) fn storage(root: &Path) -> Result<Option<Storage>, String> {
    let parent = Dir::open_ambient_dir(root.parent().ok_or(INVALID)?, ambient_authority())
        .map_err(|_| INVALID)?;
    let name = root
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or(INVALID)?;
    let dir = child(&parent, name).map_err(|e| e.to_string())?;
    if optional_child(&dir, ".situate")
        .map_err(|e| e.to_string())?
        .is_none()
    {
        return Ok(None);
    }
    Storage::open(root, "")
        .map(Some)
        .map_err(|_| INVALID.into())
}

fn read_legacy(storage: &Storage) -> Result<Option<Vec<u8>>, String> {
    match storage.dir.symlink_metadata(FILE) {
        Ok(meta) if meta.is_file() && !meta.file_type().is_symlink() => {}
        Ok(_) => return Err(INVALID.into()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(INVALID.into()),
    }
    storage
        .read_named(FILE, MAX_STATE)
        .map_err(|_| INVALID.into())
}

struct LocalState {
    incarnation: String,
    bytes: Option<Vec<u8>>,
    state: State,
}

struct Snapshot {
    bytes: Option<Vec<u8>>,
    plugins: std::collections::BTreeMap<String, Result<LocalState, String>>,
}

fn local_state(root: &Path, id: &str) -> Result<LocalState, String> {
    let incarnation = folder::incarnation(root, id)?;
    let marker = folder::metadata(&folder::plugin(root, id)?)?;
    read_local(root, id, &marker, incarnation)
}

fn read_local(
    root: &Path,
    id: &str,
    marker: &Dir,
    incarnation: String,
) -> Result<LocalState, String> {
    let bytes = device_activation::records_root(root, id, marker, Some(&incarnation), false)?
        .map(|dir| folder::read(&dir, folder::STATE))
        .transpose()?
        .flatten();
    decode_local(id, incarnation, bytes)
}

fn decode_local(
    id: &str,
    incarnation: String,
    bytes: Option<Vec<u8>>,
) -> Result<LocalState, String> {
    let (state, _) = decode(bytes.as_deref())?;
    if bytes.is_some()
        && (state.plugins.len() != 1
            || state.plugins[0].id != id
            || state.plugins[0].incarnation.as_deref() != Some(incarnation.as_str()))
    {
        return Err(INVALID.into());
    }
    Ok(LocalState {
        incarnation,
        bytes,
        state,
    })
}

pub(super) fn read_state(root: &Path, store: &Storage) -> Result<Option<Vec<u8>>, String> {
    let snapshot = read_snapshot(root, store)?;
    for local in snapshot.plugins.values() {
        if let Err(error) = local {
            return Err(error.clone());
        }
    }
    Ok(snapshot.bytes)
}

pub(super) fn prepare_legacy_metadata(root: &Path, store: &Storage) -> Result<(), String> {
    if read_legacy(store)?.is_some() || !legacy_artifacts(store)?.is_empty() {
        read_snapshot(root, store)?;
    }
    Ok(())
}

fn read_snapshot(root: &Path, store: &Storage) -> Result<Snapshot, String> {
    if read_legacy(store)?.is_some() {
        let _migration = store
            .lock_named("plugin-migration.lock")
            .map_err(|_| "native.plugins.stateBusy")?;
        // Re-read after admission: a completed migration must never be replayed.
        if let Some(bytes) = read_legacy(store)? {
            let (legacy, _) = decode(Some(&bytes))?;
            let mut ambiguous = false;
            for entry in &legacy.plugins {
                let Some(inventory) = inventory(root).map_err(|e| e.to_string())? else {
                    continue;
                };
                let Some(plugin) =
                    optional_child(&inventory, &entry.id).map_err(|e| e.to_string())?
                else {
                    continue;
                };
                let marker = folder::metadata(&plugin)?;
                if folder::read(&marker, "fresh-installation")?.is_some()
                    && folder::read(&marker, "credential-migration")?.is_none()
                {
                    continue;
                }
                let already_migrating = folder::read(&marker, "credential-migration")?.is_some();
                let historical_owner = entry.revision.as_ref().is_some_and(|revision| {
                    sources::at_revision(
                        root,
                        &sources::PackageRevision {
                            plugin_id: entry.id.clone(),
                            revision: revision.clone(),
                            incarnation: None,
                        },
                    )
                    .is_ok()
                });
                if !already_migrating && !historical_owner {
                    ambiguous = true;
                    continue;
                }
                folder::incarnation(root, &entry.id)?;
                if folder::read(&marker, "credential-migration")?.is_none() {
                    save_result(folder::replace(&marker, "credential-migration", b"pending"))?;
                }
                if folder::read(&marker, folder::STATE)?.is_none() {
                    if let Some(attempt) = &legacy.publication {
                        publication::migrate_record(store, &marker, attempt)?;
                    }
                    let local = State {
                        version: 1,
                        generation: legacy.generation.clone(),
                        plugins: vec![EnabledState {
                            incarnation: Some(folder::incarnation(root, &entry.id)?),
                            ..entry.clone()
                        }],
                        publication: legacy.publication.clone(),
                    };
                    save_result(folder::replace(
                        &marker,
                        folder::STATE,
                        &serde_json::to_vec(&local).map_err(|_| INVALID)?,
                    ))?;
                }
                let local = folder::read(&marker, folder::STATE)?.ok_or(INVALID)?;
                let (local, _) = decode(Some(&local))?;
                if local.plugins.len() != 1
                    || local.plugins[0].id != entry.id
                    || local.plugins[0].enabled != entry.enabled
                    || local.plugins[0].revision != entry.revision
                    || local.publication != legacy.publication
                {
                    return Err(INVALID.into());
                }
                if let Some(attempt) = &local.publication {
                    publication::migrate_record(store, &marker, attempt)?;
                }
                folder::sync_metadata(&marker)?;
                crate::durable_storage::sync_directory(&plugin)
                    .map_err(|_| "native.plugins.stateOutcomeUnknown")?;
                crate::durable_storage::sync_directory(&inventory)
                    .map_err(|_| "native.plugins.stateOutcomeUnknown")?;
            }
            if ambiguous {
                let recovery = drafts::ensure_child(&store.dir, "plugin-metadata-legacy")
                    .map_err(|e| e.to_string())?;
                let name = format!("plugin-state-{}.json", legacy.generation);
                if let Some(existing) = folder::read(&recovery, &name)? {
                    if existing != bytes {
                        return Err(INVALID.into());
                    }
                } else {
                    save_result(folder::replace(&recovery, &name, &bytes))?;
                }
                folder::sync_metadata(&recovery)?;
                crate::durable_storage::sync_directory(&store.dir)
                    .map_err(|_| "native.plugins.stateOutcomeUnknown")?;
                archive_legacy_artifacts(store)?;
            }
            publication::remove_legacy_records(store)?;
            store.dir.remove_file(FILE).map_err(|_| INVALID)?;
            crate::durable_storage::sync_directory(&store.dir)
                .map_err(|_| "native.plugins.stateOutcomeUnknown")?;
        }
    }
    archive_legacy_artifacts(store)?;
    assemble_snapshot(
        folder::owners(root)?
            .into_iter()
            .map(|id| {
                let local = local_state(root, &id);
                (id, local)
            })
            .collect(),
    )
}

fn assemble_snapshot(
    plugins: std::collections::BTreeMap<String, Result<LocalState, String>>,
) -> Result<Snapshot, String> {
    let mut state = decode(None)?.0;
    let mut hash = Sha1CD::default();
    for (id, local) in &plugins {
        hash.update(id.as_bytes());
        if let Ok(local) = local {
            hash.update(local.incarnation.as_bytes());
        }
    }
    for (id, local) in &plugins {
        if let Ok(local) = local
            && let Some(bytes) = &local.bytes
        {
            hash.update(id.as_bytes());
            hash.update(bytes);
            state.plugins.extend(local.state.plugins.clone());
        }
    }
    let bytes = if plugins.is_empty() {
        None
    } else {
        let digest = hash.finalize_cd().map_err(|_| INVALID)?;
        let mut generation = [0; 16];
        generation.copy_from_slice(&digest[..16]);
        state.generation = uuid::Uuid::from_bytes(generation).to_string();
        Some(serde_json::to_vec(&state).map_err(|_| INVALID)?)
    };
    Ok(Snapshot { bytes, plugins })
}

fn legacy_artifacts(store: &Storage) -> Result<Vec<String>, String> {
    let mut names = vec![];
    for entry in store.dir.entries().map_err(|_| INVALID)? {
        let name = entry.map_err(|_| INVALID)?.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        let attempt = name
            .strip_prefix("plugin-publication-")
            .and_then(|value| {
                value
                    .strip_suffix(".json")
                    .or_else(|| value.strip_suffix(".tmp"))
            })
            .or_else(|| {
                name.strip_prefix("plugin-state-")
                    .and_then(|value| value.strip_suffix(".tmp"))
            });
        if attempt.is_some_and(canonical_uuid) {
            let metadata = store.dir.symlink_metadata(name).map_err(|_| INVALID)?;
            if metadata.file_type().is_symlink() {
                return Err(INVALID.into());
            }
            if !metadata.is_file() {
                continue;
            }
            if names.len() == MAX_FILES {
                return Err(PluginError::TooLarge.to_string());
            }
            names.push(name.to_owned());
        }
    }
    Ok(names)
}

fn archive_legacy_artifacts(store: &Storage) -> Result<(), String> {
    let names = legacy_artifacts(store)?;
    if names.is_empty() {
        return Ok(());
    }
    let recovery =
        drafts::ensure_child(&store.dir, "plugin-metadata-legacy").map_err(|e| e.to_string())?;
    for name in names {
        crate::durable_storage::rename_noreplace(&store.dir, &name, &recovery, &name)
            .map_err(|_| "native.plugins.stateOutcomeUnknown")?;
    }
    folder::sync_metadata(&recovery)?;
    crate::durable_storage::sync_directory(&store.dir)
        .map_err(|_| "native.plugins.stateOutcomeUnknown".into())
}

pub(super) fn decode(bytes: Option<&[u8]>) -> Result<(State, Option<String>), String> {
    let Some(bytes) = bytes else {
        return Ok((
            State {
                version: 1,
                generation: uuid::Uuid::new_v4().to_string(),
                plugins: vec![],
                publication: None,
            },
            None,
        ));
    };
    let state: State = serde_json::from_slice(bytes).map_err(|_| INVALID)?;
    let mut ids = HashSet::new();
    if state.version != 1
        || uuid::Uuid::parse_str(&state.generation).is_err()
        || state.plugins.len() > MAX_PACKAGES
        || state.plugins.iter().any(|p| {
            !valid_id(&p.id)
                || !ids.insert(&p.id)
                || p.revision
                    .as_deref()
                    .is_some_and(|r| !sources::valid_revision(r))
        })
        || state
            .publication
            .as_deref()
            .is_some_and(|id| uuid::Uuid::parse_str(id).is_err())
    {
        return Err(INVALID.into());
    }
    let mut hash = Sha1CD::default();
    hash.update(bytes);
    let revision = hash
        .finalize_cd()
        .map_err(|_| INVALID)?
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    Ok((state, Some(revision)))
}

pub(super) fn retained(root: &Path) -> Result<(State, Option<String>), String> {
    let bytes = storage(root)?
        .map(|store| read_state(root, &store))
        .transpose()?
        .flatten();
    let (state, revision) = decode(bytes.as_deref())?;
    let mut checked = HashSet::new();
    for id in folder::owners(root)? {
        let local = local_state(root, &id)?;
        if let Some(attempt) = local.state.publication
            && checked.insert(attempt.clone())
            && publication::status(root, &attempt)?.status
                != publication::PublicationStatus::Published
        {
            return Err("native.plugins.stateOutcomeUnknown".into());
        }
    }
    Ok((state, revision))
}

// A group publication writes the same attempt to every owner. Reading its
// evidence already checks all owners, so do it once per snapshot, never across snapshots.
#[derive(Default)]
struct Publications<'a> {
    pending: bool,
    errors: HashMap<&'a str, Option<String>>,
}

impl<'a> Publications<'a> {
    fn inspect(root: &Path, snapshot: &'a Snapshot) -> Self {
        let mut checks = Self::default();
        for local in snapshot.plugins.values().flatten() {
            if let Some(attempt) = local.state.publication.as_deref() {
                checks.errors.entry(attempt).or_insert_with(|| {
                    match publication::status(root, attempt) {
                        Ok(record) => {
                            checks.pending |=
                                record.status != publication::PublicationStatus::Published;
                            None
                        }
                        Err(error) => Some(error),
                    }
                });
            }
        }
        checks
    }

    fn check(&self, local: &LocalState) -> Result<(), String> {
        if self.pending {
            return Err("native.plugins.stateOutcomeUnknown".into());
        }
        if let Some(id) = local.state.publication.as_deref()
            && let Some(error) = &self.errors[id]
        {
            return Err(error.clone());
        }
        Ok(())
    }
}

pub fn list(root: &Path) -> Result<Listing, String> {
    let packages = super::list(root).map_err(|error| error.to_string())?;
    let snapshot = storage(root).and_then(|store| match store {
        Some(store) => read_snapshot(root, &store),
        None => assemble_snapshot(Default::default()),
    });
    list_snapshot(root, packages, snapshot.as_ref())
}

/// Inspects the inventory without initializing or migrating plugin state.
/// `None` means the caller must prepare legacy state under its write admission.
pub fn inspect(root: &Path) -> Result<Option<Listing>, String> {
    Catalog::default().inspect(root)
}

/// One session's immutable source revisions. Activation, publication and
/// installation identity are read afresh, never inferred from cached code.
#[derive(Default)]
pub struct Catalog {
    pinned: HashMap<String, (sources::PackageRevision, Arc<Sources>)>,
}

impl Catalog {
    pub fn source(&self, package: &sources::PackageRevision) -> Option<Arc<Sources>> {
        self.pinned
            .get(&package.plugin_id)
            .filter(|(key, _)| key == package)
            .map(|(_, source)| source.clone())
    }

    /// A matching state digest alone cannot vouch for unpinned sources or
    /// publication evidence, which can change without rewriting that state.
    pub fn unchanged(&self, root: &Path, revision: &str) -> Result<bool, String> {
        let Some(store) = storage(root)? else {
            return Ok(false);
        };
        let Some(snapshot) = read_installed_snapshot(root, &store)? else {
            return Ok(false);
        };
        if decode(snapshot.bytes.as_deref())?.1.as_deref() != Some(revision) {
            return Ok(false);
        }
        let publications = Publications::inspect(root, &snapshot);
        Ok(snapshot.plugins.iter().all(|(id, local)| {
            let Ok(local) = local else { return false };
            publications.check(local).is_ok()
                && self.pinned.get(id).is_some_and(|(key, _)| {
                    key.incarnation.as_ref() == Some(&local.incarnation)
                        && local
                            .state
                            .plugins
                            .first()
                            .and_then(|entry| entry.revision.as_ref())
                            == Some(&key.revision)
                })
        }))
    }

    pub fn inspect(&mut self, root: &Path) -> Result<Option<Listing>, String> {
        let snapshot = match storage(root) {
            Ok(Some(store)) => match read_installed_snapshot(root, &store) {
                Ok(Some(snapshot)) => Ok(snapshot),
                Ok(None) => return Ok(None),
                Err(error) => Err(error),
            },
            Ok(None) => assemble_snapshot(Default::default()),
            Err(error) => Err(error),
        };
        let snapshot = match snapshot {
            Ok(snapshot) => snapshot,
            Err(error) => {
                return list_snapshot(
                    root,
                    super::list(root).map_err(|e| e.to_string())?,
                    Err(&error),
                )
                .map(Some);
            }
        };
        let packages = snapshot
            .plugins
            .iter()
            .map(|(id, local)| {
                let pinned = local.as_ref().is_ok_and(|s| {
                    s.state
                        .plugins
                        .first()
                        .is_some_and(|p| p.revision.is_some())
                });
                let mut summary = PluginSummary {
                    id: id.clone(),
                    manifest: None,
                    error: None,
                    revision: None,
                };
                if !pinned {
                    match super::validate(root, id) {
                        Ok(manifest) => summary.manifest = Some(manifest),
                        Err(error) => summary.error = Some(error.to_string()),
                    }
                }
                summary
            })
            .collect();
        let mut retained = HashMap::new();
        let mut budget = 32 * 1024 * 1024usize;
        let listing = list_with(root, packages, Ok(&snapshot), |package| {
            let source = match self.source(package) {
                Some(source) => source,
                None => Arc::new(sources::at_revision(root, package)?),
            };
            let size = source
                .service_entry
                .iter()
                .chain(&source.ui_entry)
                .chain(source.modules.values())
                .map(String::len)
                .sum::<usize>()
                + source.skills.iter().map(|s| s.text.len()).sum::<usize>();
            if let Some(left) = budget.checked_sub(size) {
                budget = left;
                retained.insert(package.plugin_id.clone(), (package.clone(), source.clone()));
            }
            Ok(source.manifest.clone())
        })?;
        self.pinned = retained;
        if listing
            .plugins
            .iter()
            .any(|entry| entry.error.as_deref() == Some("native.content.store.busy"))
        {
            return Err("native.plugins.stateBusy".into());
        }
        Ok((!has_unpinned_sources(&listing)).then_some(listing))
    }
}

pub fn inspect_revision(root: &Path) -> Result<Option<String>, String> {
    let Some(store) = storage(root)? else {
        return Ok(None);
    };
    let snapshot = read_installed_snapshot(root, &store)?.ok_or(CONFLICT)?;
    decode(snapshot.bytes.as_deref()).map(|(_, revision)| revision)
}

fn read_installed_snapshot(root: &Path, store: &Storage) -> Result<Option<Snapshot>, String> {
    installed_snapshot(root, store, SnapshotPurpose::Inventory)
}

enum SnapshotPurpose {
    Inventory,
    Admission,
}

fn installed_snapshot(
    root: &Path,
    store: &Storage,
    purpose: SnapshotPurpose,
) -> Result<Option<Snapshot>, String> {
    if read_legacy(store)?.is_some() || !legacy_artifacts(store)?.is_empty() {
        return Ok(None);
    }
    let mut plugins = std::collections::BTreeMap::new();
    let Some(inventory) = inventory(root).map_err(|e| e.to_string())? else {
        return assemble_snapshot(plugins).map(Some);
    };
    let activation = device_activation::local_root(root)?;
    for id in package_ids(&inventory).map_err(|e| e.to_string())? {
        let local = (|| {
            if !valid_id(&id) {
                return Err(PluginError::InvalidPath.to_string());
            }
            let plugin = child(&inventory, &id).map_err(|e| e.to_string())?;
            let Some(marker) =
                optional_child(&plugin, ".runtime").map_err(|error| error.to_string())?
            else {
                return Ok(None);
            };
            let Some(identity) = folder::read_identity(&marker)? else {
                if folder::read(&marker, folder::STATE)?.is_some() {
                    return Err(INVALID.into());
                }
                return Ok(None);
            };
            let bytes = match activation.as_ref() {
                Some(dir) => device_activation::owner(dir, &id, &identity, false)?
                    .map(|dir| folder::read(&dir, folder::STATE))
                    .transpose()?
                    .flatten(),
                None => folder::read(&marker, folder::STATE)?,
            };
            decode_local(&id, identity, bytes).map(Some)
        })();
        plugins.insert(
            id,
            match local {
                Ok(Some(local)) => Ok(local),
                // New packages need write admission to initialize. They cannot run yet,
                // but must not prevent checking other owners and their publications.
                Ok(None) if matches!(purpose, SnapshotPurpose::Admission) => Err(CONFLICT.into()),
                Ok(None) => return Ok(None),
                Err(error) => Err(error),
            },
        );
    }
    assemble_snapshot(plugins).map(Some)
}

fn list_snapshot(
    root: &Path,
    packages: Vec<PluginSummary>,
    snapshot: Result<&Snapshot, &String>,
) -> Result<Listing, String> {
    list_with(root, packages, snapshot, |package| {
        sources::at_revision(root, package).map(|s| s.manifest)
    })
}

fn list_with(
    root: &Path,
    packages: Vec<PluginSummary>,
    snapshot: Result<&Snapshot, &String>,
    mut pinned_manifest: impl FnMut(&sources::PackageRevision) -> Result<PluginManifest, String>,
) -> Result<Listing, String> {
    let revision = snapshot
        .ok()
        .map(|snapshot| decode(snapshot.bytes.as_deref()))
        .transpose()?
        .and_then(|(_, revision)| revision);
    let publications = snapshot
        .ok()
        .map(|snapshot| Publications::inspect(root, snapshot))
        .unwrap_or_default();
    let plugins = packages
        .into_iter()
        .map(|package| {
            let local = snapshot.map_err(Clone::clone).and_then(|snapshot| {
                snapshot
                    .plugins
                    .get(&package.id)
                    .ok_or_else(|| INVALID.to_string())?
                    .as_ref()
                    .map_err(Clone::clone)
            });
            let (incarnation, retained, state_error) = match local {
                Ok(local) => {
                    let error = publications.check(local).err();
                    (
                        Some(local.incarnation.clone()),
                        local.state.plugins.first(),
                        error,
                    )
                }
                Err(error) => (None, None, Some(error)),
            };
            let pinned = retained.and_then(|entry| entry.revision.clone());
            let (manifest, mut error) = if let Some(revision) = &pinned {
                match pinned_manifest(&sources::PackageRevision {
                    incarnation: incarnation.clone(),
                    plugin_id: package.id.clone(),
                    revision: revision.clone(),
                }) {
                    Ok(manifest) => (Some(manifest), None),
                    Err(error) => (None, Some(error)),
                }
            } else {
                (package.manifest, package.error)
            };
            error = state_error.or(error);
            if publications.pending {
                error = Some("native.plugins.stateOutcomeUnknown".into());
            }
            let required_app_version = manifest
                .as_ref()
                .and_then(PluginManifest::required_update)
                .map(str::to_owned);
            let device_setup_required =
                match manifest.as_ref().map(|m| device_setup::required(root, m)) {
                    Some(Ok(required)) => required,
                    Some(Err(problem)) => {
                        error.get_or_insert(problem);
                        true
                    }
                    None => false,
                };
            Summary {
                activation_pending: retained.is_none() && error.is_none(),
                device_setup_required,
                id: package.id,
                enabled: error.is_none()
                    && !device_setup_required
                    && required_app_version.is_none()
                    && retained.is_some_and(|entry| entry.enabled),
                manifest,
                error,
                revision: pinned,
                incarnation,
                required_app_version,
            }
        })
        .collect();
    Ok(Listing { plugins, revision })
}

fn has_unpinned_sources(listing: &Listing) -> bool {
    listing
        .plugins
        .iter()
        .any(|plugin| plugin.enabled && plugin.revision.is_none())
}

/// Pins enabled legacy source before production hosts expose runtime revisions or code.
/// Failed packages remain unpinned and unavailable; healthy packages are prepared together.
/// This does not enable plugins or resume execution.
pub fn prepare(root: &Path) -> Result<Listing, String> {
    prepare_with_write_marker(root, || {})
}

pub fn prepare_with_write_marker(
    root: &Path,
    mut mark_write: impl FnMut(),
) -> Result<Listing, String> {
    let store = match storage(root) {
        Ok(Some(store)) => store,
        Ok(None) | Err(_) => return list(root),
    };
    let _lock = store
        .lock_named("plugin-state.lock")
        .map_err(|_| "native.plugins.stateBusy")?;
    let packages = super::list(root).map_err(|error| error.to_string())?;
    let snapshot = match read_installed_snapshot(root, &store) {
        Ok(Some(snapshot)) => Ok(snapshot),
        Ok(None) => {
            mark_write();
            read_snapshot(root, &store)
        }
        Err(error) => Err(error),
    };
    let listing = list_snapshot(root, packages, snapshot.as_ref())?;
    if !has_unpinned_sources(&listing) {
        return Ok(listing);
    }
    let snapshot = snapshot?;
    let (mut state, _) = decode(snapshot.bytes.as_deref())?;
    state.plugins.retain(|entry| {
        listing
            .plugins
            .iter()
            .any(|plugin| plugin.id == entry.id && plugin.error.is_none())
    });
    let mut failures = Vec::new();
    let mut changed = false;
    let unpinned: HashSet<_> = listing
        .plugins
        .iter()
        .filter(|p| p.enabled && p.revision.is_none())
        .map(|p| p.id.as_str())
        .collect();
    for plugin in state
        .plugins
        .iter_mut()
        .filter(|p| unpinned.contains(p.id.as_str()))
    {
        mark_write();
        let result = super::sources::snapshot(root, &plugin.id).and_then(|package| {
            super::sources::at_revision(root, &package)?;
            Ok(package.revision)
        });
        match result {
            Ok(revision) => {
                plugin.revision = Some(revision);
                changed = true;
            }
            Err(error) => failures.push((plugin.id.clone(), error)),
        }
    }
    if changed {
        save_state(root, &store, &mut state)?;
    }
    let mut listing = list(root)?;
    for (id, error) in failures {
        if let Some(plugin) = listing.plugins.iter_mut().find(|p| p.id == id) {
            plugin.manifest = None;
            plugin.enabled = false;
            plugin.error = Some(error);
        }
    }
    Ok(listing)
}

pub fn uninstall(
    root: &Path,
    id: &str,
    expected_revision: Option<&str>,
) -> Result<Option<String>, String> {
    if !valid_id(id) {
        return Err(PluginError::InvalidPath.to_string());
    }
    let store = storage(root)?.ok_or(INVALID)?;
    let _lock = store
        .lock_named("plugin-state.lock")
        .map_err(|_| "native.plugins.stateBusy")?;
    let listing = list(root)?;
    if listing.revision.as_deref() != expected_revision {
        return Err(CONFLICT.into());
    }
    let inventory = inventory(root).map_err(|e| e.to_string())?.ok_or(INVALID)?;
    let target = child(&inventory, id).map_err(|_| CONFLICT)?;
    let expected_identity = listing
        .plugins
        .iter()
        .find(|plugin| plugin.id == id)
        .and_then(|plugin| plugin.incarnation.as_deref())
        .ok_or(CONFLICT)?;
    let metadata = child(&target, ".runtime").map_err(|_| CONFLICT)?;
    if folder::read(&metadata, "identity")?.as_deref() != Some(expected_identity.as_bytes()) {
        return Err(CONFLICT.into());
    }
    for plugin in &listing.plugins {
        if plugin.id == id {
            continue;
        }
        let manifest = plugin.manifest.as_ref().ok_or("native.plugins.stateBusy")?;
        if manifest
            .dependencies
            .iter()
            .flatten()
            .any(|dependency| dependency == id)
        {
            return Err("native.plugins.stateBusy".into());
        }
    }
    drafts::validate_trial_tree(&target).map_err(|e| e.to_string())?;
    #[cfg(test)]
    publication::fail_at("uninstall-before").map_err(|_| "native.plugins.stateBusy")?;
    #[cfg(test)]
    if publication::fail_at("uninstall-partial").is_err() {
        child(&target, ".runtime")
            .map_err(|_| "native.plugins.stateOutcomeUnknown")?
            .remove_file("identity")
            .map_err(|_| "native.plugins.stateOutcomeUnknown")?;
        return Err("native.plugins.stateOutcomeUnknown".into());
    }
    drop(metadata);
    target
        .remove_open_dir_all()
        .map_err(|_| "native.plugins.stateOutcomeUnknown")?;
    if optional_child(&inventory, id)
        .map_err(|_| "native.plugins.stateOutcomeUnknown")?
        .is_some()
    {
        return Err("native.plugins.stateOutcomeUnknown".into());
    }
    #[cfg(test)]
    publication::fail_at("uninstall-sync").map_err(|_| "native.plugins.stateOutcomeUnknown")?;
    crate::durable_storage::sync_directory(&inventory)
        .map_err(|_| "native.plugins.stateOutcomeUnknown")?;
    device_activation::forget(root, id, expected_identity)?;
    list(root)
        .map(|listing| listing.revision)
        .map_err(|_| "native.plugins.stateOutcomeUnknown".into())
}

pub(crate) enum ReceiveState {
    Inactive,
    #[cfg(any(target_vendor = "apple", windows))]
    Pinned(String),
    Busy,
}

pub(crate) fn receive_state(root: &Path, id: &str) -> Result<ReceiveState, String> {
    let plugin = folder::plugin(root, id)?;
    let Some(marker) = optional_child(&plugin, ".runtime").map_err(|e| e.to_string())? else {
        return Ok(ReceiveState::Inactive);
    };
    let incarnation = folder::read_identity(&marker)?.ok_or(INVALID)?;
    let state = read_local(root, id, &marker, incarnation)?.state;
    if state.publication.as_ref().is_some_and(|attempt| {
        !publication::status(root, attempt)
            .is_ok_and(|record| record.status == publication::PublicationStatus::Published)
    }) {
        return Ok(ReceiveState::Busy);
    }
    Ok(
        match state.plugins.into_iter().find(|entry| entry.enabled) {
            None => ReceiveState::Inactive,
            #[cfg(any(target_vendor = "apple", windows))]
            Some(entry) => entry
                .revision
                .map_or(ReceiveState::Busy, ReceiveState::Pinned),
            #[cfg(not(any(target_vendor = "apple", windows)))]
            Some(_) => ReceiveState::Busy,
        },
    )
}

pub fn previously_published(
    root: &Path,
    package: &sources::PackageRevision,
) -> Result<bool, String> {
    let id = &package.plugin_id;
    let local = local_state(root, id)?;
    if package.incarnation.as_ref() != Some(&local.incarnation) {
        return Err(CONFLICT.into());
    }
    if let Some(attempt) = &local.state.publication
        && local
            .state
            .plugins
            .iter()
            .any(|entry| entry.revision.as_ref() == Some(&package.revision))
    {
        return Ok(
            publication::status(root, attempt)?.status == publication::PublicationStatus::Published
        );
    }
    // The activation origin is recorded per revision only after successful publication.
    Ok(scheduling::store::activation_origin(root, id, &package.revision)?.is_some())
}

pub fn check_enabled(root: &Path, id: &str) -> Result<(), String> {
    if !valid_id(id) {
        return Err(PluginError::InvalidPath.to_string());
    }
    let manifest = match enabled_state(root, id)?.revision {
        Some(revision) => sources::manifest_at_revision(root, id, &revision)?,
        None => {
            let code = code(root, id).map_err(|error| error.to_string())?;
            let bytes = read_source_bytes(&code, "plugin.json", MAX_MANIFEST)
                .map_err(|error| error.to_string())?;
            parse_manifest(id, &bytes).map_err(|error| error.to_string())?
        }
    };
    device_setup::require_ready(root, &manifest)
}

impl Catalog {
    /// Resolve only the pinned manifests reachable from this action. The installation
    /// snapshot still covers all owners: an unfinished group publication blocks admission.
    pub fn active_revisions(
        &self,
        root: &Path,
        plugin: &str,
        blocked: impl Fn(&str) -> bool,
    ) -> Result<HashMap<String, Option<String>>, String> {
        let store = storage(root)?.ok_or("native.plugins.disabled")?;
        let snapshot =
            installed_snapshot(root, &store, SnapshotPurpose::Admission)?.ok_or(CONFLICT)?;
        let publications = Publications::inspect(root, &snapshot);
        let mut active = HashMap::new();
        let mut pending = vec![plugin.to_owned()];
        while let Some(id) = pending.pop() {
            if active.contains_key(&id) {
                continue;
            }
            if blocked(&id) {
                return Err("native.plugins.recoveryBlocked".into());
            }
            let state = selected(&publications, &snapshot, &id)?;
            let revision = state.revision.ok_or(CONFLICT)?;
            let package = sources::PackageRevision {
                plugin_id: id.clone(),
                revision: revision.clone(),
                incarnation: state.incarnation,
            };
            let manifest = match self.source(&package) {
                Some(source) => source.manifest.clone(),
                None => sources::at_revision(root, &package)?.manifest,
            };
            device_setup::require_ready(root, &manifest)?;
            pending.extend(manifest.dependencies.unwrap_or_default());
            active.insert(id, Some(revision));
        }
        Ok(active)
    }
}

fn enabled_state(root: &Path, id: &str) -> Result<EnabledState, String> {
    let Some(store) = storage(root)? else {
        return Err("native.plugins.disabled".into());
    };
    let snapshot = read_snapshot(root, &store)?;
    selected(&Publications::inspect(root, &snapshot), &snapshot, id)
}

fn selected(
    publications: &Publications<'_>,
    snapshot: &Snapshot,
    id: &str,
) -> Result<EnabledState, String> {
    let local = snapshot
        .plugins
        .get(id)
        .ok_or("native.plugins.disabled")?
        .as_ref()
        .map_err(Clone::clone)?;
    publications.check(local)?;
    local
        .state
        .plugins
        .iter()
        .find(|entry| entry.enabled)
        .cloned()
        .ok_or_else(|| "native.plugins.disabled".into())
}

pub fn load(root: &Path, id: &str) -> Result<Sources, String> {
    if !valid_id(id) {
        return Err(PluginError::InvalidPath.to_string());
    }
    let plugin = enabled_state(root, id)?;
    let source = match &plugin.revision {
        Some(revision) => super::sources::at_revision(
            root,
            &super::sources::PackageRevision {
                incarnation: None,
                plugin_id: id.into(),
                revision: revision.clone(),
            },
        ),
        None => Err(PluginError::Unavailable.to_string()),
    }?;
    device_setup::require_ready(root, &source.manifest)?;
    Ok(source)
}

fn sources(root: &Path, id: &str) -> Result<Sources, PluginError> {
    let code = code(root, id)?;
    let manifest = validate_code(&code, id)?;
    let files = drafts::entries(&code).map_err(|_| PluginError::ReadFailed)?;
    collect_sources(
        manifest,
        files
            .iter()
            .filter(|file| !file.is_directory)
            .map(|file| file.path.as_str()),
        |path, limit| read_text(&code, path, limit),
    )
}

pub(super) fn collect_sources<'a>(
    manifest: PluginManifest,
    paths: impl IntoIterator<Item = &'a str>,
    mut read: impl FnMut(&str, u64) -> Result<String, PluginError>,
) -> Result<Sources, PluginError> {
    let mut remaining = MAX_DECLARED_TEXT;
    let mut read = |path: &str| {
        let text = read(path, MAX_TEXT.min(remaining))?;
        remaining -= text.len() as u64;
        Ok::<_, PluginError>(text)
    };
    let service_entry = manifest
        .service_entry
        .as_deref()
        .map(&mut read)
        .transpose()?;
    let ui_entry = manifest.ui_entry.as_deref().map(&mut read).transpose()?;
    let mut skills = Vec::new();
    for path in &manifest.skills {
        skills.push(Skill {
            path: path.clone(),
            text: read(path)?,
        });
    }
    let mut modules = std::collections::BTreeMap::new();
    if service_entry.is_some() || ui_entry.is_some() {
        for path in paths {
            if path.to_ascii_lowercase().ends_with(".js")
                && manifest.service_entry.as_deref() != Some(path)
                && manifest.ui_entry.as_deref() != Some(path)
            {
                modules.insert(path.to_owned(), read(path)?);
            }
        }
    }
    Ok(Sources {
        manifest,
        service_entry,
        ui_entry,
        modules,
        skills,
    })
}

/// Select only the presented immutable revision. A local disable or replacement
/// invalidates the inventory token even if the package ID has not changed.
pub fn adopt(
    root: &Path,
    package: &sources::PackageRevision,
    automatic: bool,
    expected: &str,
) -> Result<String, String> {
    adopt_on_platform(root, package, automatic, expected, std::env::consts::OS)
}

fn adopt_on_platform(
    root: &Path,
    package: &sources::PackageRevision,
    automatic: bool,
    expected: &str,
    platform: &str,
) -> Result<String, String> {
    let id = &package.plugin_id;
    if package.incarnation.is_none() || sources::head(root, id)? != *package {
        return Err(CONFLICT.into());
    }
    let listing = list(root)?;
    if listing.revision.as_deref() != Some(expected)
        || !listing.plugins.iter().any(|entry| {
            entry.id == *id && entry.activation_pending && entry.incarnation == package.incarnation
        })
    {
        return Err(CONFLICT.into());
    }
    if automatic && (!device_setup::trusted(root)? || !device_setup::suggested(root, package)?) {
        return Err(CONFLICT.into());
    }
    let source = sources::at_revision(root, package)?;
    if (automatic
        && (!source.manifest.missing_declarations().is_empty()
            || device_setup::deferred(root, &source.manifest)?))
        || !source.manifest.supports_platform(platform)
        || source
            .manifest
            .dependencies
            .iter()
            .flatten()
            .any(|dependency| {
                !listing.plugins.iter().any(|entry| {
                    entry.id == *dependency && entry.enabled && entry.revision.is_some()
                })
            })
    {
        return Err(PluginError::Unavailable.to_string());
    }
    set_enabled_revision(root, id, true, Some(expected), Some(&package.revision))
}

fn dependent_ids<'a>(
    root: &Path,
    mut disabled: HashSet<String>,
    plugins: impl Iterator<Item = (&'a str, Option<&'a str>)>,
) -> HashSet<String> {
    let mut consumers = Vec::new();
    for (name, revision) in plugins {
        let manifest = match revision {
            Some(revision) => super::sources::manifest_at_revision(root, name, revision),
            None => super::validate(root, name).map_err(|error| error.to_string()),
        };
        // An unreadable manifest establishes no dependency edges for this package.
        if let Ok(manifest) = manifest {
            consumers.push((name.to_owned(), manifest.dependencies.unwrap_or_default()));
        }
    }
    loop {
        let before = disabled.len();
        for (consumer, dependencies) in &consumers {
            if dependencies
                .iter()
                .any(|dependency| disabled.contains(dependency))
            {
                disabled.insert(consumer.clone());
            }
        }
        if disabled.len() == before {
            break;
        }
    }
    disabled
}

// The profile isn't bound yet. Read its activation records directly, never the
// workspace's legacy state.
fn profile_state(root: &Path, activation: &Dir, id: &str) -> Result<Option<(Dir, State)>, String> {
    let Some(identity) = folder::existing_incarnation(root, id)? else {
        return Ok(None);
    };
    let Some(dir) = device_activation::owner(activation, id, &identity, false)? else {
        return Ok(None);
    };
    let Some(bytes) = folder::read(&dir, folder::STATE)? else {
        return Ok(None);
    };
    let local = decode_local(id, identity, Some(bytes))?;
    Ok(Some((dir, local.state)))
}

pub(super) fn profile_revision(
    root: &Path,
    activation: &Dir,
    id: &str,
) -> Result<Option<String>, String> {
    Ok(profile_state(root, activation, id)?
        .and_then(|(_, state)| state.plugins[0].revision.clone()))
}

pub(super) fn disable_retired_dependents(
    root: &Path,
    inventory: &Dir,
    activation: &Dir,
    retired: &HashSet<String>,
) -> Result<bool, String> {
    let mut records = Vec::new();
    // Removing an editable manifest does not unpublish the selected revision.
    let mut names = directory_names(inventory, valid_id).map_err(|error| error.to_string())?;
    names.sort();
    for name in names {
        // Unreadable records remain isolated by the runtime. Never rewrite them.
        if !retired.contains(&name)
            && let Ok(record) = profile_state(root, activation, &name)
        {
            records.push((name, record));
        }
    }
    // Include disabled intermediates when resuming a partial write.
    let affected = dependent_ids(
        root,
        retired.clone(),
        records.iter().map(|(name, record)| {
            (
                name.as_str(),
                record
                    .as_ref()
                    .and_then(|(_, state)| state.plugins[0].revision.as_deref()),
            )
        }),
    );
    for (name, record) in records {
        let Some((dir, mut state)) = record else {
            continue;
        };
        let entry = &mut state.plugins[0];
        if entry.enabled && affected.contains(&name) {
            entry.enabled = false;
            state.generation = uuid::Uuid::new_v4().to_string();
            let bytes = serde_json::to_vec(&state).map_err(|_| INVALID)?;
            save_result(folder::replace(&dir, folder::STATE, &bytes))?;
            #[cfg(test)]
            publication::fail_at("mail-consumer")
                .map_err(|_| "native.plugins.stateOutcomeUnknown")?;
        }
    }
    Ok(affected.len() > retired.len())
}

pub fn set_enabled(
    root: &Path,
    id: &str,
    enabled: bool,
    expected_revision: Option<&str>,
) -> Result<String, String> {
    set_enabled_revision(root, id, enabled, expected_revision, None)
}

pub(super) fn set_enabled_revision(
    root: &Path,
    id: &str,
    enabled: bool,
    expected_revision: Option<&str>,
    active_revision: Option<&str>,
) -> Result<String, String> {
    if !valid_id(id) {
        return Err(PluginError::InvalidPath.to_string());
    }
    child(
        &inventory(root).map_err(|e| e.to_string())?.ok_or(INVALID)?,
        id,
    )
    .map_err(|e| e.to_string())?;
    let store = storage(root)?.ok_or_else(|| PluginError::Unavailable.to_string())?;
    let _lock = store
        .lock_named("plugin-state.lock")
        .map_err(|_| "native.plugins.stateBusy")?;
    let previous = read_state(root, &store)?;
    let (mut state, revision) = decode(previous.as_deref())?;
    if revision.as_deref() != expected_revision {
        return Err(CONFLICT.into());
    }
    retained(root)?;
    if enabled {
        let source = if let Some(revision) = active_revision.or_else(|| {
            state
                .plugins
                .iter()
                .find(|p| p.id == id)
                .and_then(|p| p.revision.as_deref())
        }) {
            super::sources::at_revision(
                root,
                &super::sources::PackageRevision {
                    incarnation: None,
                    plugin_id: id.into(),
                    revision: revision.into(),
                },
            )?
        } else {
            sources(root, id).map_err(|e| e.to_string())?
        };
        device_setup::require_ready(root, &source.manifest)?;
    }
    if !enabled {
        let disabled = dependent_ids(
            root,
            HashSet::from([id.to_owned()]),
            state
                .plugins
                .iter()
                .filter(|p| p.enabled)
                .map(|p| (p.id.as_str(), p.revision.as_deref())),
        );
        for plugin in &mut state.plugins {
            if disabled.contains(&plugin.id) {
                plugin.enabled = false;
            }
        }
    }
    if let Some(entry) = state.plugins.iter_mut().find(|p| p.id == id) {
        entry.enabled = enabled;
        if let Some(revision) = active_revision {
            entry.revision = Some(revision.into());
        }
    } else {
        if state.plugins.len() == MAX_PACKAGES {
            return Err(PluginError::TooLarge.to_string());
        }
        state.plugins.push(EnabledState {
            id: id.into(),
            enabled,
            incarnation: Some(folder::incarnation(root, id)?),
            revision: active_revision.map(String::from),
        });
    }
    if read_state(root, &store)? != previous {
        return Err(CONFLICT.into());
    }
    save_state(root, &store, &mut state)
}

pub(super) fn save_state(
    root: &Path,
    _store: &Storage,
    state: &mut State,
) -> Result<String, String> {
    state.generation = uuid::Uuid::new_v4().to_string();
    let mut changed = false;
    for entry in &state.plugins {
        let result = (|| -> Result<(), String> {
            let plugin = folder::plugin(root, &entry.id)?;
            if entry.incarnation.as_deref() != Some(folder::incarnation(root, &entry.id)?.as_str())
            {
                return Err(CONFLICT.into());
            }
            let marker = folder::metadata(&plugin)?;
            let activation = device_activation::records_root(
                root,
                &entry.id,
                &marker,
                entry.incarnation.as_deref(),
                true,
            )?
            .ok_or(INVALID)?;
            let local = State {
                version: 1,
                generation: state.generation.clone(),
                plugins: vec![entry.clone()],
                publication: state.publication.clone(),
            };
            let bytes = serde_json::to_vec(&local).map_err(|_| INVALID)?;
            save_result(folder::replace(&activation, folder::STATE, &bytes))?;
            changed = true;
            #[cfg(test)]
            publication::fail_at("state-entry")
                .map_err(|_| "native.plugins.stateOutcomeUnknown")?;
            Ok(())
        })();
        if let Err(error) = result {
            return Err(if changed {
                "native.plugins.stateOutcomeUnknown".into()
            } else {
                error
            });
        }
    }
    #[cfg(test)]
    if publication::fail_at("state-sync").is_err() {
        return Err("native.plugins.stateOutcomeUnknown".into());
    }
    let store = storage(root)?.ok_or(INVALID)?;
    decode(read_snapshot(root, &store)?.bytes.as_deref())?
        .1
        .ok_or_else(|| INVALID.into())
}

pub(super) fn with_pinned_source<T>(
    root: &Path,
    id: &str,
    action: impl FnOnce() -> Result<T, String>,
) -> Result<T, String> {
    if !valid_id(id) {
        return Err(PluginError::InvalidPath.to_string());
    }
    let store = storage(root)?.ok_or(INVALID)?;
    let _lock = store
        .lock_named("plugin-state.lock")
        .map_err(|_| "native.plugins.stateBusy")?;
    let (mut state, _) = retained(root)?;
    if let Some(entry) = state
        .plugins
        .iter_mut()
        .find(|p| p.id == id && p.enabled && p.revision.is_none())
    {
        entry.revision = Some(super::sources::snapshot(root, id)?.revision);
        save_state(root, &store, &mut state)?;
    }
    action()
}

fn save_result(result: Result<bool, String>) -> Result<(), String> {
    match result {
        Ok(true) => Ok(()),
        Ok(false) => Err("native.plugins.stateOutcomeUnknown".into()),
        Err(_) => Err("native.plugins.stateSaveFailed".into()),
    }
}

#[cfg(test)]
#[path = "runtime_performance.rs"]
mod performance;

#[cfg(test)]
#[path = "runtime_tests.rs"]
mod tests;
