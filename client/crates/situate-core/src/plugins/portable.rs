use super::*;
use crate::{
    durable_storage::sync_directory,
    portable_json::{Budget, Limits, Record, field},
};
use cap_fs_ext::DirExt;
use serde::de::{DeserializeSeed, Error as _, MapAccess};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::Write,
};

use super::{
    portable_history as history,
    scheduling::store::{DEVICES_DIR, portable as schedules},
};

pub(crate) mod area;
pub(crate) mod conflict;
mod git;
pub(crate) mod shared;

const MAX_ENTRIES: usize = 8192;
const MAX_BYTES: usize = 12 * 1024 * 1024;
// Ordinary package entries keep their existing bound. Additional loose Git
// objects consume the same storage budget, including their paths and indexes.
const OBJECT_OVERHEAD: usize = 256;
const RECORD_CEILING: usize = MAX_ENTRIES + MAX_BYTES / OBJECT_OVERHEAD;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Projection {
    Local,
    Transport,
}

impl Projection {
    fn budget(self) -> Option<EntryBudget> {
        (self == Self::Transport).then(EntryBudget::new)
    }
}

struct EntryBudget {
    ordinary: usize,
    bytes: usize,
}

impl EntryBudget {
    fn new() -> Self {
        Self {
            ordinary: MAX_ENTRIES,
            bytes: MAX_BYTES,
        }
    }

    fn reserve(&mut self, index: usize, path: &str, directory: bool) -> io::Result<()> {
        let object = !directory
            && path
                .split_once("/.situate/history.git/objects/")
                .is_some_and(|(_, name)| {
                    let Some((prefix, suffix)) = name.split_once('/') else {
                        return false;
                    };
                    history::entry(&["objects", prefix, suffix], false)
                });
        if !object {
            self.ordinary = self
                .ordinary
                .checked_sub(1)
                .ok_or_else(|| invalid("Too many plugin entries"))?;
        }
        if index >= MAX_ENTRIES {
            self.charge(OBJECT_OVERHEAD)?;
        }
        Ok(())
    }

    fn charge(&mut self, size: usize) -> io::Result<()> {
        self.bytes = self
            .bytes
            .checked_sub(size)
            .ok_or_else(|| invalid("Portable plugin storage exceeds limits"))?;
        Ok(())
    }
}
const MAX_INFLATED: usize = 64 * 1024 * 1024;
const MAX_FILE: u64 = 2 * MAX_TEXT;

#[derive(Clone, Serialize, PartialEq, Eq)]
struct Entry {
    path: String,
    bytes: Option<Vec<u8>>,
}

#[derive(Clone, Serialize, PartialEq, Eq)]
#[serde(transparent)]
pub(crate) struct Records(Vec<Entry>);

pub(crate) enum ExistingPluginChange {
    #[cfg(any(target_vendor = "apple", windows))]
    Source { id: String },
    Schedules {
        id: String,
        previous: Vec<u8>,
        next: Vec<u8>,
    },
}

impl<'de> Deserialize<'de> for Records {
    fn deserialize<D: serde::Deserializer<'de>>(decoder: D) -> Result<Self, D::Error> {
        Budget::new(Limits {
            records: RECORD_CEILING,
            bytes: MAX_BYTES,
        })
        .list::<Entry>()
        .deserialize(decoder)
        .and_then(|entries| {
            let mut budget = EntryBudget::new();
            for (index, entry) in entries.iter().enumerate() {
                budget
                    .reserve(index, &entry.path, entry.bytes.is_none())
                    .map_err(D::Error::custom)?;
                if let Some(data) = &entry.bytes {
                    budget.charge(data.len()).map_err(D::Error::custom)?;
                }
            }
            Ok(Self(entries))
        })
    }
}

impl Entry {
    fn is_history(&self) -> bool {
        self.path.ends_with("/.situate/history.git") || self.path.contains("/.situate/history.git/")
    }
}

impl Record for Entry {
    fn read<'de, A: MapAccess<'de>>(mut map: A, budget: &mut Budget) -> Result<Self, A::Error> {
        #[derive(Deserialize)]
        #[serde(field_identifier, rename_all = "snake_case")]
        enum Key {
            Path,
            Bytes,
        }
        let (mut path, mut bytes) = (None, None);
        while let Some(key) = map.next_key()? {
            match key {
                Key::Path => field(&mut path, &mut map, "path", |map| {
                    map.next_value_seed(budget.name(MAX_PATH + 160))
                })?,
                Key::Bytes => field(&mut bytes, &mut map, "bytes", |map| {
                    map.next_value_seed(budget.optional_bytes(MAX_FILE as usize))
                })?,
            }
        }
        Ok(Self {
            path: path.ok_or_else(|| A::Error::missing_field("path"))?,
            bytes: bytes.unwrap_or_default(),
        })
    }
}

pub(super) type Entries<'a> = BTreeMap<&'a str, Option<&'a [u8]>>;

pub(super) fn invalid(reason: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, reason)
}

pub(super) fn portable_path(path: &str) -> bool {
    path.is_ascii()
        && path.len() <= MAX_PATH
        && path.split('/').count() <= MAX_DEPTH
        && path.split('/').all(|name| {
            let folded = name.to_ascii_lowercase();
            name.len() <= 255
                && !reserved(name)
                && !name.contains(['<', '>', '"', '|', '?', '*'])
                && !crate::ignored_files::is_ignored(name)
                && folded != ".env"
                && !folded.starts_with(".env.")
        })
        && crate::content::validate_portable_path(path).is_ok()
}

fn code_path(parts: &[&str]) -> bool {
    let path = parts.join("/");
    source_path(&path).is_ok() && portable_path(&path)
}

#[derive(PartialEq, Eq)]
enum Kind {
    Portable,
    Activation,
    Local,
    Lock,
}

fn classify(path: &str, dir: bool) -> io::Result<Kind> {
    use Kind::*;
    fn history_marker(parts: &[&str], dir: bool) -> bool {
        match (parts, dir) {
            ([], true) | (["drafts"], true) => true,
            (["history.git", rest @ ..], _) => {
                (rest.is_empty() && dir) || history::entry(rest, dir)
            }
            _ => false,
        }
    }
    let parts: Vec<_> = path.split('/').collect();
    let supported = match (parts.as_slice(), dir) {
        (["plugins"], true) => true,
        (["plugins", id, rest @ ..], _) if valid_id(id) => match (rest, dir) {
            ([], true) | (["code" | "config" | "data" | "drafts" | ".runtime"], true) => true,
            ([".runtime", "identity" | "fresh-installation"], false) => true,
            ([".runtime", "credentials.json" | "credential-migration"], false) => return Ok(Local),
            ([".runtime", folder::STATE], false) => return Ok(Activation),
            ([".runtime", name], false) if publication_attempt(name).is_some() => {
                return Ok(Activation);
            }
            ([".runtime", rest @ ..], dir) => schedules::entry(rest, dir).is_some(),
            (
                [".situate", "content.lock"] | ["config" | "data", ".situate", "content.lock"],
                false,
            ) => return Ok(Lock),
            ([".situate", suffix @ ..], _) | (["config" | "data", ".situate", suffix @ ..], _) => {
                history_marker(suffix, dir)
            }
            (["code", suffix @ ..], _) => code_path(suffix),
            (["config" | "data", suffix @ ..], _) => portable_path(&suffix.join("/")),
            (["drafts", uuid, suffix @ ..], _) if canonical_uuid(uuid) => match (suffix, dir) {
                ([], true) | (["code"], true) | ([".situate", "plugin-draft.json"], false) => true,
                ([".situate", "content.lock"], false) => return Ok(Lock),
                ([".situate", marker @ ..], _) => history_marker(marker, dir),
                (["code", suffix @ ..], _) => code_path(suffix),
                _ => false,
            },
            _ => false,
        },
        _ => false,
    };
    if supported && path.len() <= MAX_PATH + 160 {
        Ok(Portable)
    } else {
        Err(invalid("Unclassified plugin state"))
    }
}

fn publication_attempt(name: &str) -> Option<&str> {
    name.strip_prefix("plugin-publication-")?
        .strip_suffix(".json")
        .filter(|id| canonical_uuid(id))
}

impl Records {
    pub(crate) fn without_activation(mut self) -> Self {
        self.0.retain(|entry| {
            !classify(&entry.path, entry.bytes.is_none()).is_ok_and(|kind| kind == Kind::Activation)
        });
        self
    }

    fn package_entries(&self, id: &str) -> Entries<'_> {
        self.0
            .iter()
            .filter(|e| e.path.split('/').nth(1) == Some(id))
            .map(|e| (e.path.as_str(), e.bytes.as_deref()))
            .collect()
    }

    fn packages(&self) -> BTreeMap<&str, Vec<&Entry>> {
        let mut packages = BTreeMap::<_, Vec<_>>::new();
        for entry in &self.0 {
            if let Some(id) = entry.path.split('/').nth(1) {
                packages.entry(id).or_default().push(entry);
            }
        }
        packages
    }

    pub(crate) fn added_inactive_package(&self, before: &Records) -> io::Result<Option<String>> {
        let local: BTreeMap<_, _> = before
            .0
            .iter()
            .map(|entry| (&entry.path, &entry.bytes))
            .collect();
        let remote: BTreeMap<_, _> = self
            .0
            .iter()
            .map(|entry| (&entry.path, &entry.bytes))
            .collect();
        if local
            .iter()
            .any(|(path, bytes)| remote.get(path) != Some(bytes))
        {
            return Ok(None);
        }
        let mut package = None;
        for entry in self
            .0
            .iter()
            .filter(|entry| !local.contains_key(&entry.path))
        {
            if entry.path == "plugins" {
                continue;
            }
            let Some(id) = entry
                .path
                .strip_prefix("plugins/")
                .and_then(|path| path.split('/').next())
            else {
                return Ok(None);
            };
            if package.is_some_and(|existing| existing != id)
                || (package.is_none() && local.contains_key(&format!("plugins/{id}")))
                || classify(&entry.path, entry.bytes.is_none())? == Kind::Activation
            {
                return Ok(None);
            }
            package = Some(id);
        }
        Ok(package.map(str::to_owned))
    }

    pub(crate) fn existing_inactive_change(
        &self,
        before: &Records,
        at_verified_base: bool,
    ) -> io::Result<Option<ExistingPluginChange>> {
        fn map(records: &Records) -> Entries<'_> {
            records
                .0
                .iter()
                .map(|entry| (entry.path.as_str(), entry.bytes.as_deref()))
                .collect()
        }
        Self::change_between(
            &map(before),
            &self.checked_entries(Projection::Transport)?,
            at_verified_base,
        )
    }

    fn change_between(
        local: &Entries<'_>,
        remote: &Entries<'_>,
        at_verified_base: bool,
    ) -> io::Result<Option<ExistingPluginChange>> {
        let changed: BTreeSet<&str> = local
            .keys()
            .chain(remote.keys())
            .copied()
            .filter(|path| local.get(path) != remote.get(path))
            .collect();
        let Some(id) = changed
            .first()
            .and_then(|path| path.strip_prefix("plugins/"))
            .and_then(|path| path.split('/').next())
        else {
            return Ok(None);
        };
        let package = format!("plugins/{id}");
        let prefix = format!("{package}/");
        let identity = format!("{prefix}.runtime/identity");
        if !valid_id(id)
            || changed.iter().any(|path| !path.starts_with(&prefix))
            || local.get(&*package) != Some(&None)
            || remote.get(&*package) != Some(&None)
            || !local.contains_key(&*identity)
            || local.get(&*identity) != remote.get(&*identity)
            || local.iter().chain(remote.iter()).any(|(path, bytes)| {
                path.starts_with(&prefix)
                    && matches!(classify(path, bytes.is_none()), Ok(Kind::Activation))
            })
        {
            return Ok(None);
        }
        let schedules = format!("{prefix}.runtime/schedules.json");
        if changed.len() == 1
            && changed.contains(schedules.as_str())
            && let (Some(Some(previous)), Some(Some(next))) = (
                local.get(schedules.as_str()),
                remote.get(schedules.as_str()),
            )
            && schedules::is_selection_change(previous, next)?
        {
            return Ok(Some(ExistingPluginChange::Schedules {
                id: id.into(),
                previous: previous.to_vec(),
                next: next.to_vec(),
            }));
        }

        #[cfg(not(any(target_vendor = "apple", windows)))]
        {
            let _ = at_verified_base;
            Ok(None)
        }
        #[cfg(any(target_vendor = "apple", windows))]
        {
            let mut changed = changed;
            if at_verified_base {
                // The verified comparison covers each imported storage area.
                // A selection still requires a checked source revision.
                let selection = format!("{prefix}config/{}", device_setup::SELECTION);
                changed.retain(|path| {
                    let mut parts = path.split('/').skip(2);
                    match (parts.next(), parts.next()) {
                        (Some("config" | "data" | "drafts"), _) => *path == selection,
                        (Some(".runtime"), Some("schedule-runs" | "schedule-manual-runs")) => {
                            !remote.contains_key(*path)
                        }
                        _ => true,
                    }
                });
                if changed.is_empty() {
                    return Ok(Some(ExistingPluginChange::Source { id: id.into() }));
                }
            }
            Self::source_successor(id, &prefix, local, remote, &changed)
        }
    }

    #[cfg(any(target_vendor = "apple", windows))]
    fn source_successor(
        id: &str,
        prefix: &str,
        local: &Entries<'_>,
        remote: &Entries<'_>,
        changed: &BTreeSet<&str>,
    ) -> io::Result<Option<ExistingPluginChange>> {
        let code = format!("{prefix}code/");
        let history = format!("{prefix}.situate/history.git/");
        let main = format!("{history}refs/heads/main");
        let config = format!("{prefix}config");
        let selection = format!("{config}/{}", device_setup::SELECTION);
        let selected = changed.contains(selection.as_str());
        if selected && !selection_successor(local, remote, &config, &selection)? {
            return Ok(None);
        }
        let metadata = format!("{config}/.situate");
        let config_main = format!("{metadata}/history.git/refs/heads/main");
        if changed.iter().any(|path| {
            if selected
                && (*path == selection
                    || *path == config_main
                    || (!local.contains_key(path)
                        && (*path == config
                            || *path == metadata
                            || path.starts_with(&format!("{metadata}/")))))
            {
                return false;
            }
            !path.starts_with(&code)
                && (!path.starts_with(&history) || (*path != main && local.contains_key(path)))
        }) {
            return Ok(None);
        }
        let old = local
            .get(main.as_str())
            .and_then(|bytes| *bytes)
            .and_then(|bytes| std::str::from_utf8(bytes).ok())
            .and_then(|value| git2::Oid::from_str(value.trim()).ok())
            .ok_or_else(|| invalid("Missing installed plugin history"))?;
        let mut successor = false;
        validate_records(remote, &mut |plugin, incarnation, repo, head| {
            if plugin == id && (selected || head != old) {
                if selected
                    && !remote[selection.as_str()]
                        .and_then(|bytes| {
                            serde_json::from_slice::<sources::PackageRevision>(bytes).ok()
                        })
                        .is_some_and(|p| {
                            p.plugin_id == id
                                && p.incarnation.as_deref() == Some(incarnation)
                                && sources::valid_revision(&p.revision)
                                && git2::Oid::from_str(&p.revision).is_ok_and(|published| {
                                    published == head
                                        || repo
                                            .graph_descendant_of(head, published)
                                            .unwrap_or(false)
                                })
                        })
                {
                    return Ok(());
                }
                successor = (head == old
                    || repo
                        .graph_descendant_of(head, old)
                        .map_err(io::Error::other)?)
                    && matches_code_tree(repo, old, local, &code)?
                    && matches_code_tree(repo, head, remote, &code)?;
            }
            Ok(())
        })?;
        Ok(successor.then(|| ExistingPluginChange::Source { id: id.into() }))
    }

    pub(crate) fn restore_source(
        mut self,
        selection: &sources::PackageRevision,
        history: &Records,
    ) -> io::Result<Self> {
        for entry in self.0.iter().chain(&history.0) {
            if classify(&entry.path, entry.bytes.is_none())? != Kind::Portable {
                return Err(invalid("Expected inactive plugin records"));
            }
        }
        let id = &selection.plugin_id;
        let prefix = format!("plugins/{id}/code/");
        let matches = |plugin: &str, incarnation: &str| {
            plugin == id && selection.incarnation.as_deref() == Some(incarnation)
        };
        let mut clean = false;
        let files = self
            .0
            .iter()
            .map(|e| (e.path.as_str(), e.bytes.as_deref()))
            .collect();
        self.validate_with_source_history(|plugin, incarnation, repo, head| {
            if matches(plugin, incarnation) {
                clean = matches_code_tree(repo, head, &files, &prefix)?;
            }
            Ok(())
        })?;
        if !clean {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        let mut restored = false;
        history.validate_with_source_history(|plugin, incarnation, repo, _| {
            if matches(plugin, incarnation) {
                // The validated package ODB contains only this installation's
                // reachable commits, never another owner's workspace objects.
                self.replace_code(repo, &selection.revision, &prefix)?;
                restored = true;
            }
            Ok(())
        })?;
        if !restored {
            return Err(invalid("Missing plugin revision"));
        }
        self.validate()?;
        Ok(self)
    }

    pub(crate) fn install_schedule_change(
        dir: &Dir,
        previous: &[u8],
        next: &[u8],
    ) -> io::Result<()> {
        let name = "schedules.json";
        if read(dir, name, MAX_FILE)? != previous {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        if !folder::replace(dir, name, next).map_err(io::Error::other)? {
            return Err(io::Error::other(
                "Schedule durability could not be confirmed",
            ));
        }
        Ok(())
    }

    pub(crate) fn matches_staged_package(
        &self,
        dir: &Dir,
        id: &str,
        direct: bool,
    ) -> io::Result<bool> {
        if !self.check_package(dir, id, false)? {
            return Ok(false);
        }
        let prefix = format!("plugins/{id}");
        let mut observed = Vec::new();
        let mut deleted = HashSet::new();
        let mut remaining = Some(EntryBudget::new());
        scan(
            dir,
            &prefix,
            &mut observed,
            &mut remaining,
            &mut deleted,
            true,
        )?;
        observed.sort_unstable_by(|a, b| a.path.cmp(&b.path));
        let prefix = format!("{prefix}/");
        Ok(deleted.is_empty()
            && observed.iter().eq(self
                .0
                .iter()
                .filter(|e| e.path.starts_with(&prefix) && !(direct && e.is_history()))))
    }

    #[cfg(any(target_vendor = "apple", windows))]
    pub(crate) fn package_contains_only_portable_entries(
        &self,
        dir: &Dir,
        id: &str,
    ) -> io::Result<bool> {
        self.check_package(dir, id, true)
    }

    fn check_package(&self, dir: &Dir, id: &str, local: bool) -> io::Result<bool> {
        fn check(
            dir: &Dir,
            parent: &str,
            paths: &HashSet<&str>,
            local_marker: Option<&str>,
            retained: &mut bool,
        ) -> io::Result<bool> {
            for entry in dir.entries()? {
                let entry = entry?;
                // Only an installed package is retained in local recovery.
                // A staged package must match its verified inventory exactly.
                if local_marker.is_some() && crate::ignored_files::git_artifact(&entry)? {
                    continue;
                }
                let name = entry.file_name();
                let Some(name) = name.to_str() else {
                    return Ok(false);
                };
                if local_marker == Some(parent)
                    && crate::content::git_snapshot::is_retained_delete_name(name)
                {
                    *retained = true;
                    continue;
                }
                let metadata = dir.symlink_metadata(name)?;
                let path = format!("{parent}/{name}");
                if metadata.is_file()
                    && metadata.len() == 0
                    && (matches!(classify(&path, false), Ok(Kind::Lock))
                        || (local_marker.is_some()
                            && parent.ends_with("/.situate")
                            && area::is_anchor(name)))
                {
                    continue;
                }
                let template =
                    path.split_once("/.situate/history.git/")
                        .is_some_and(|(_, name)| {
                            (name == shared::SHARED && metadata.is_file() && metadata.len() == 0)
                                || matches!(
                                    name,
                                    "info"
                                        | "hooks"
                                        | "objects/info"
                                        | "objects/pack"
                                        | "refs/tags"
                                        | "description"
                                        | "hooks/README.sample"
                                        | "info/exclude"
                                )
                                || name.strip_prefix("objects/").is_some_and(|s| {
                                    s.len() == 2
                                        && metadata.is_dir()
                                        && s.bytes().all(|b| b.is_ascii_hexdigit())
                                })
                        });
                if (!paths.contains(path.as_str()) && !template)
                    || !(metadata.is_file() || metadata.is_dir())
                {
                    return Ok(false);
                }
                if metadata.is_dir()
                    && !check(
                        &dir.open_dir_nofollow(name)?,
                        &path,
                        paths,
                        local_marker,
                        retained,
                    )?
                {
                    return Ok(false);
                }
            }
            Ok(true)
        }
        let paths = self.0.iter().map(|entry| entry.path.as_str()).collect();
        let prefix = format!("plugins/{id}");
        let marker = local.then(|| format!("{prefix}/.situate"));
        let mut retained = false;
        if !check(dir, &prefix, &paths, marker.as_deref(), &mut retained)? {
            return Ok(false);
        }
        if retained {
            self.verify_retained_deletes(HashSet::from([id.to_owned()]), |_| {
                dir.open_dir_nofollow(".situate")
            })?;
        }
        Ok(true)
    }

    pub(crate) fn capture(root: &Path, include_activation: bool) -> io::Result<Self> {
        Self::capture_tracking(root, include_activation, |_| {})
    }

    pub(crate) fn capture_tracking(
        root: &Path,
        include_activation: bool,
        track: impl FnMut(git2::Oid),
    ) -> io::Result<Self> {
        let workspace = std::path::absolute(root)?;
        let root = storage::workspace(&workspace).map_err(io::Error::other)?;
        let marker = root.open_dir_nofollow(".situate")?;
        let (mut records, deleted) =
            Self::scan_workspace(&marker, include_activation, Projection::Transport)?;
        records.normalize_histories(&marker, &workspace.join(".situate"), track)?;
        records.0.sort_unstable_by(|a, b| a.path.cmp(&b.path));
        if !deleted.is_empty() {
            let required = marker.open_dir_nofollow("plugins")?;
            records.verify_retained_deletes(deleted, |id| {
                required
                    .open_dir_nofollow(id)?
                    .open_dir_nofollow(".situate")
            })?;
        }
        Ok(records)
    }

    fn verify_retained_deletes(
        &self,
        mut deleted: HashSet<String>,
        marker: impl Fn(&str) -> io::Result<Dir>,
    ) -> io::Result<()> {
        self.validate_with_source_history(|id, _, repo, head| {
            if deleted.remove(id) {
                crate::content::git_snapshot::verify_plugin_retained_deletes(
                    repo,
                    head,
                    &marker(id)?,
                )
                .map_err(|_| invalid("Unverified retained plugin deletion"))?;
            }
            Ok(())
        })?;
        if !deleted.is_empty() {
            return Err(invalid("Missing history for retained plugin deletion"));
        }
        Ok(())
    }

    pub(crate) fn has_packages(marker: &Dir) -> io::Result<bool> {
        let mut plugins = false;
        for entry in marker.entries()? {
            let entry = entry?;
            if let Some(name) = entry.file_name().to_str() {
                let folded = name.to_ascii_lowercase();
                if folded == DEVICES_DIR {
                    if name != DEVICES_DIR || !entry.file_type()?.is_dir() {
                        return Err(invalid("Invalid scheduling device store"));
                    }
                    continue;
                }
                if folded == "plugins" {
                    if name != "plugins" {
                        return Err(invalid("Unclassified plugin state"));
                    }
                    plugins = true;
                }
                if matches!(folded.as_str(), runtime::FILE | "plugin-metadata-legacy")
                    || publication_attempt(&folded).is_some()
                {
                    return Err(invalid("Legacy workspace plugin state requires recovery"));
                }
            }
        }
        Ok(plugins)
    }

    fn scan_workspace(
        marker: &Dir,
        include_activation: bool,
        projection: Projection,
    ) -> io::Result<(Self, HashSet<String>)> {
        let plugins = Self::has_packages(marker)?;
        let mut records = Self(vec![]);
        let mut deleted = HashSet::new();
        if plugins {
            let required = marker.open_dir_nofollow("plugins")?;
            records.0.push(Entry {
                path: "plugins".into(),
                bytes: None,
            });
            let mut remaining = projection.budget();
            if let Some(budget) = &mut remaining {
                budget.reserve(0, "plugins", true)?;
            }
            scan(
                &required,
                "plugins",
                &mut records.0,
                &mut remaining,
                &mut deleted,
                include_activation,
            )?;
        }
        if plugins && area::current(marker)? {
            area::project(marker, &mut records)?;
        }
        if projection == Projection::Local {
            records.0.sort_unstable_by(|a, b| a.path.cmp(&b.path));
        }
        Ok((records, deleted))
    }

    pub(crate) fn validate(&self) -> io::Result<()> {
        self.validate_with_source_history(|_, _, _, _| Ok(()))
    }

    pub(crate) fn validate_with_source_history(
        &self,
        mut inspect: impl FnMut(&str, &str, &git2::Repository, git2::Oid) -> io::Result<()>,
    ) -> io::Result<()> {
        let files = self.checked_entries(Projection::Transport)?;
        validate_records(&files, &mut inspect)
    }

    fn checked_entries(&self, projection: Projection) -> io::Result<Entries<'_>> {
        let mut files = BTreeMap::new();
        let mut folded = HashSet::new();
        let mut budget = projection.budget();
        let mut previous = "";
        for Entry { path, bytes: data } in &self.0 {
            let kind = classify(path, data.is_none())?;
            if matches!(kind, Kind::Local | Kind::Lock)
                || path.as_str() <= previous
                || !folded.insert(path.to_ascii_lowercase())
                || path
                    .rsplit_once('/')
                    .is_some_and(|(parent, _)| files.get(parent) != Some(&None))
            {
                return Err(invalid("Invalid portable plugin entries"));
            }
            if let Some(budget) = &mut budget {
                budget.reserve(files.len(), path, data.is_none())?;
                if let Some(data) = data {
                    budget.charge(data.len())?;
                }
            }
            if data
                .as_ref()
                .is_some_and(|data| data.len() as u64 > MAX_FILE)
            {
                return Err(invalid("Portable plugin storage exceeds limits"));
            }
            files.insert(path.as_str(), data.as_deref());
            previous = path;
        }
        Ok(files)
    }

    pub(crate) fn contains_revision(&self, id: &str, revision: &str) -> io::Result<bool> {
        if !sources::valid_revision(revision) {
            return Err(invalid("Invalid plugin revision"));
        }
        let oid = git2::Oid::from_str(revision).map_err(io::Error::other)?;
        let mut found = false;
        self.validate_with_source_history(|plugin, _, repo, _| {
            if plugin == id {
                found = repo.find_commit(oid).is_ok();
            }
            Ok(())
        })?;
        Ok(found)
    }

    pub(crate) fn write_to_fresh_stage(
        &self,
        stage: &Dir,
        package: Option<&str>,
        direct: bool,
    ) -> io::Result<()> {
        for entry @ Entry { path, bytes } in &self.0 {
            if package.is_some_and(|id| path != "plugins" && path.split('/').nth(1) != Some(id))
                || (direct && entry.is_history() && !path.ends_with("/.situate/history.git"))
            {
                continue;
            }
            let kind = classify(path, bytes.is_none())?;
            let (parent, name) = path.rsplit_once('/').unwrap_or(("", path));
            let parent = if kind == Kind::Activation {
                let id = parent
                    .split('/')
                    .nth(1)
                    .ok_or_else(|| invalid("Invalid plugin owner"))?;
                ensure(&ensure(stage, "activation")?, id)?
            } else {
                parent
                    .split('/')
                    .filter(|p| !p.is_empty())
                    .try_fold(stage.try_clone()?, |dir, name| dir.open_dir_nofollow(name))?
            };
            if let Some(bytes) = bytes {
                write(&parent, name, bytes)?;
            } else {
                if path.ends_with("/.situate/history.git") {
                    write(&parent, "content.lock", b"")?;
                }
                if !direct || !entry.is_history() {
                    parent.create_dir(name)?;
                    sync_directory(&parent.open_dir_nofollow(name)?)?;
                }
            }
            sync_directory(&parent)?;
        }
        Ok(())
    }
}

// The selection travels with its own config history. Never replace divergent
// config history or local edits to the selection while installing a successor.
#[cfg(any(target_vendor = "apple", windows))]
fn selection_successor(
    local: &Entries<'_>,
    remote: &Entries<'_>,
    config: &str,
    selection: &str,
) -> io::Result<bool> {
    let history_path = format!("{config}/.situate/history.git");
    if !remote.contains_key(selection) || !remote.contains_key(history_path.as_str()) {
        return Ok(false);
    }
    let (repo, head) =
        history::validate(remote, &history_path, history::Scope::Text, None, &mut {
            MAX_INFLATED
        })?;
    let matches = |entries: &Entries<'_>, revision: git2::Oid| -> io::Result<bool> {
        let tree = repo
            .find_commit(revision)
            .and_then(|commit| commit.tree())
            .map_err(io::Error::other)?;
        let stored = tree.get_name(device_setup::SELECTION).map(|file| file.id());
        let hash = entries
            .get(selection)
            .copied()
            .flatten()
            .map(|bytes| git2::Oid::hash_object(git2::ObjectType::Blob, bytes))
            .transpose()
            .map_err(io::Error::other)?;
        Ok(stored == hash)
    };
    if !matches(remote, head)? {
        return Ok(false);
    }
    if !local.contains_key(config) {
        return Ok(true);
    }
    let old = history::validate_controls(local, &history_path)?;
    Ok(repo.graph_descendant_of(head, old).unwrap_or(false) && matches(local, old)?)
}

fn matches_code_tree(
    repo: &git2::Repository,
    revision: git2::Oid,
    records: &Entries<'_>,
    prefix: &str,
) -> io::Result<bool> {
    let tree = repo
        .find_commit(revision)
        .and_then(|commit| commit.tree())
        .map_err(io::Error::other)?;
    matches_tree(&tree, records, prefix)
}

fn matches_tree(tree: &git2::Tree<'_>, records: &Entries<'_>, prefix: &str) -> io::Result<bool> {
    let mut matched = 0;
    for (&path, bytes) in records {
        let Some(relative) = path.strip_prefix(prefix) else {
            continue;
        };
        let Ok(entry) = tree.get_path(Path::new(relative)) else {
            return Ok(false);
        };
        let same = match bytes {
            None => entry.kind() == Some(git2::ObjectType::Tree),
            Some(bytes) => {
                let blob = git2::Oid::hash_object(git2::ObjectType::Blob, bytes)
                    .map_err(io::Error::other)?;
                // Binary package files can be open in an external editor.
                matches!(
                    crate::content::classify_file(bytes),
                    Ok(crate::content::FileContent::Text(_))
                ) && entry.filemode() == 0o100644
                    && entry.id() == blob
            }
        };
        if !same {
            return Ok(false);
        }
        matched += 1;
    }
    let mut entries = 0;
    tree.walk(git2::TreeWalkMode::PreOrder, |_, _| {
        entries += 1;
        if entries > matched {
            git2::TreeWalkResult::Skip
        } else {
            git2::TreeWalkResult::Ok
        }
    })
    .map_err(io::Error::other)?;
    Ok(matched == entries)
}

fn validate_metadata<'a>(files: &Entries<'a>) -> io::Result<BTreeMap<String, (&'a str, String)>> {
    let mut draft_ids = HashSet::new();
    let mut packages = 0;
    let mut pinned = BTreeMap::new();
    for (&path, &bytes) in files {
        let Some((parent, name)) = path.rsplit_once('/') else {
            continue;
        };
        let parts: Vec<_> = path.split('/').collect();
        let id = parts[1];
        if parent == "plugins" {
            packages += 1;
            if packages > MAX_PACKAGES
                || !["code", "drafts"]
                    .iter()
                    .any(|area| files.contains_key(format!("{path}/{area}").as_str()))
            {
                return Err(invalid("Incomplete plugin package"));
            }
        }
        if matches!(parts.as_slice(), ["plugins", _, ".runtime"]) {
            identity(files, path)?;
        }
        if let ["plugins", _, ".runtime", rest @ ..] = parts.as_slice()
            && let Some(scheduled) = schedules::entry(rest, bytes.is_none())
        {
            if let Some(record) = scheduled {
                let root = parent.strip_suffix("/archive").unwrap_or(parent);
                let stored = bytes.ok_or_else(|| invalid("Missing schedule record"))?;
                schedules::validate(record, stored, |name| {
                    files
                        .get(format!("{root}/{name}").as_str())
                        .copied()
                        .flatten()
                })?;
            }
            continue;
        }
        if matches!(parts.as_slice(), ["plugins", _, ".runtime", _]) {
            let identity = identity(files, parent)?;
            let bytes = bytes.ok_or_else(|| invalid("Invalid plugin metadata"))?;
            if bytes.len() as u64 > MAX_MANIFEST {
                return Err(invalid("Plugin metadata exceeds limits"));
            }
            if name == "fresh-installation" && bytes != b"new" {
                return Err(invalid("Unknown plugin installation state"));
            }
            if name == folder::STATE {
                let (state, _) = runtime::decode(Some(bytes)).map_err(io::Error::other)?;
                let [entry] = state.plugins.as_slice() else {
                    return Err(invalid("Invalid plugin runtime owner"));
                };
                if entry.id != id
                    || entry.incarnation.as_deref() != Some(identity)
                    || (entry.enabled && entry.revision.is_none())
                    || (state.publication.as_ref().is_some_and(|attempt| {
                        !files.contains_key(
                            format!("{parent}/plugin-publication-{attempt}.json").as_str(),
                        )
                    }))
                {
                    return Err(invalid("Unbound plugin activation state"));
                }
                let package = format!("plugins/{id}");
                if !files.contains_key(format!("{package}/code/plugin.json").as_str()) {
                    return Err(invalid("Missing installed plugin source"));
                }
                if let Some(revision) = &entry.revision {
                    let history = format!("{package}/.situate/history.git");
                    if !files.contains_key(history.as_str()) {
                        return Err(invalid("Missing plugin activation history"));
                    }
                    pinned.insert(history, (id, revision.clone()));
                }
            } else if let Some(attempt) = publication_attempt(name) {
                let publication: publication::Publication = serde_json::from_slice(bytes)
                    .map_err(|_| invalid("Unsupported plugin publication record"))?;
                if publication.attempt != attempt
                    || publication.status != publication::PublicationStatus::Published
                {
                    return Err(invalid("Unresolved plugin publication record"));
                }
            }
        }
        if matches!(name, "config" | "data")
            && parent == format!("plugins/{id}")
            && !files.contains_key(format!("{path}/.situate").as_str())
        {
            return Err(invalid("Missing plugin storage history"));
        }
        if name == ".situate"
            && (!files.contains_key(format!("{path}/history.git").as_str())
                || !files.contains_key(format!("{path}/drafts").as_str()))
        {
            return Err(invalid("Incomplete plugin history"));
        }
        if let ["plugins", _, "drafts", draft] = parts.as_slice() {
            let metadata = files
                .get(format!("{path}/.situate/plugin-draft.json").as_str())
                .copied()
                .flatten()
                .ok_or_else(|| invalid("Missing plugin draft metadata"))?;
            if metadata.len() as u64 > MAX_MANIFEST {
                return Err(invalid("Plugin metadata exceeds limits"));
            }
            let info: drafts::DraftInfo = serde_json::from_slice(metadata)
                .map_err(|_| invalid("Unsupported plugin draft"))?;
            if info.version != 1
                || info.id != *draft
                || info.plugin_id != id
                || !draft_ids.insert(info.id)
                || !files.contains_key(format!("{path}/code").as_str())
            {
                return Err(invalid("Invalid plugin draft owner"));
            }
        }
        if let ["plugins", _, "config" | "data", area, ..] = parts.as_slice()
            && *area != ".situate"
            && bytes.is_some_and(|bytes| {
                bytes.len() as u64 > MAX_TEXT || std::str::from_utf8(bytes).is_err()
            })
        {
            return Err(invalid("Unsupported plugin storage file"));
        }
        if matches!(parts.as_slice(), ["plugins", _, "code", "plugin.json"]) {
            validate_sources(id, |relative, limit| {
                let data = files
                    .get(format!("{parent}/{relative}").as_str())
                    .copied()
                    .flatten()
                    .ok_or(PluginError::InvalidManifest)?;
                if data.len() as u64 > limit {
                    return Err(PluginError::TooLarge);
                }
                String::from_utf8(data.to_vec()).map_err(|_| PluginError::InvalidManifest)
            })
            .map_err(io::Error::other)?;
        }
    }
    Ok(pinned)
}

fn validate_records(
    files: &Entries<'_>,
    inspect: &mut impl FnMut(&str, &str, &git2::Repository, git2::Oid) -> io::Result<()>,
) -> io::Result<()> {
    let pinned = validate_metadata(files)?;
    let mut inflated = MAX_INFLATED;
    for (&path, &bytes) in files {
        if bytes.is_none() && path.ends_with("/.situate/history.git") {
            let scope = history::Scope::for_history(path);
            let manifest = pinned
                .get(path)
                .map(|(id, revision)| (*id, revision.as_str()));
            let (repo, head) = history::validate(files, path, scope, manifest, &mut inflated)?;
            if let Some(id) = path
                .strip_prefix("plugins/")
                .and_then(|path| path.strip_suffix("/.situate/history.git"))
                .filter(|id| valid_id(id))
                && let Ok(incarnation) = identity(files, &format!("plugins/{id}/.runtime"))
            {
                inspect(id, incarnation, &repo, head)?;
            }
        }
    }
    Ok(())
}

fn identity<'a>(files: &Entries<'a>, runtime: &str) -> io::Result<&'a str> {
    files
        .get(format!("{runtime}/identity").as_str())
        .copied()
        .flatten()
        .and_then(|bytes| std::str::from_utf8(bytes).ok())
        .filter(|id| canonical_uuid(id))
        .ok_or_else(|| invalid("Missing plugin identity"))
}

fn scan(
    dir: &Dir,
    prefix: &str,
    records: &mut Vec<Entry>,
    remaining: &mut Option<EntryBudget>,
    deleted: &mut HashSet<String>,
    include_activation: bool,
) -> io::Result<()> {
    for entry in dir.entries()? {
        let entry = entry?;
        let filename = entry.file_name();
        let Some(name) = filename.to_str() else {
            if prefix == "plugins" {
                continue;
            }
            return Err(invalid("Unclassified plugin path"));
        };
        if crate::ignored_files::is_ignored(name) || (prefix == "plugins" && !valid_id(name)) {
            continue;
        }
        let metadata = dir.symlink_metadata(name)?;
        if prefix == "plugins" && metadata.is_file() {
            continue;
        }
        if !(metadata.is_dir() || metadata.is_file()) || metadata.is_symlink() {
            return Err(invalid("Not a regular plugin file or directory"));
        }
        let path = format!("{prefix}/{name}");
        if crate::content::git_snapshot::is_retained_delete_name(name)
            && let ["plugins", id, ".situate"] = prefix.split('/').collect::<Vec<_>>().as_slice()
        {
            deleted.insert((*id).into());
            continue;
        }
        if prefix.ends_with("/.situate")
            && area::is_anchor(name)
            && metadata.is_file()
            && metadata.len() == 0
        {
            continue;
        }
        if name == shared::SHARED && prefix.ends_with("/.situate/history.git") {
            if !metadata.is_file() || metadata.len() != 0 {
                return Err(invalid("Invalid plugin history binding"));
            }
            if let Some(budget) = remaining {
                budget.reserve(records.len(), &path, false)?;
            }
            records.push(Entry {
                path,
                bytes: Some(Vec::new()),
            });
            continue;
        }
        match classify(&path, metadata.is_dir())? {
            Kind::Activation if !include_activation => continue,
            Kind::Local if name == "credentials.json" => continue,
            Kind::Local => {
                if read(dir, name, 8)? != b"complete" {
                    return Err(invalid("Plugin credential migration is not complete"));
                }
                continue;
            }
            Kind::Lock if metadata.len() == 0 => continue,
            Kind::Lock => return Err(invalid("Unrecognized plugin history lock")),
            _ => {}
        }
        if let Some(budget) = remaining {
            budget.reserve(records.len(), &path, metadata.is_dir())?;
        }
        if metadata.is_dir() {
            if path.ends_with("/.situate/history.git") {
                let lock = dir.symlink_metadata("content.lock")?;
                if !lock.is_file() || lock.is_symlink() || lock.len() != 0 {
                    return Err(invalid("Invalid plugin history lock"));
                }
            }
            records.push(Entry {
                path: path.clone(),
                bytes: None,
            });
            // An interrupted save can leave an editor recovery draft. It stays
            // with its owner; check_package still refuses to displace it.
            if path.ends_with("/.situate/drafts") {
                crate::content::portable_drafts::read_local_records(&dir.open_dir_nofollow(name)?)
                    .map_err(io::Error::other)?;
                continue;
            }
            if remaining.is_none() && path.ends_with("/.situate/history.git/objects") {
                continue;
            }
            scan(
                &dir.open_dir_nofollow(name)?,
                &path,
                records,
                remaining,
                deleted,
                include_activation,
            )?;
        } else {
            #[cfg(unix)]
            {
                use cap_std::fs::MetadataExt;
                if !path.contains("/.situate/history.git/") && metadata.mode() & 0o7111 != 0 {
                    return Err(invalid("Unsupported plugin file mode"));
                }
            }
            let limit = remaining
                .as_ref()
                .map_or(MAX_FILE, |budget| MAX_FILE.min(budget.bytes as u64));
            let bytes = read(dir, name, limit)?;
            if let Some(budget) = remaining {
                budget.charge(bytes.len())?;
            }
            records.push(Entry {
                path,
                bytes: Some(bytes),
            });
        }
    }
    Ok(())
}

fn read(dir: &Dir, name: &str, limit: u64) -> io::Result<Vec<u8>> {
    let mut options = OpenOptions::new();
    options.read(true).follow(FollowSymlinks::No).nonblock(true);
    let file = dir.open_with(name, &options)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || cap_fs_ext::MetadataExt::nlink(&metadata) != 1 {
        return Err(invalid("Not a regular unlinked plugin file"));
    }
    let mut bytes = Vec::new();
    file.take(limit + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(invalid("Portable plugin storage exceeds limits"));
    }
    Ok(bytes)
}

fn ensure(parent: &Dir, name: &str) -> io::Result<Dir> {
    match parent.create_dir(name) {
        Ok(()) => sync_directory(parent)?,
        Err(err) if err.kind() == io::ErrorKind::AlreadyExists => (),
        Err(err) => return Err(err),
    }
    parent.open_dir_nofollow(name)
}

fn write(parent: &Dir, name: &str, bytes: &[u8]) -> io::Result<()> {
    let mut options = OpenOptions::new();
    options
        .write(true)
        .create_new(true)
        .follow(FollowSymlinks::No);
    situate_host::fs::private_file_options(&mut options);
    let mut file = parent.open_with(name, &options)?;
    file.write_all(bytes)?;
    file.sync_all()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decode(json: &str, records: usize, bytes: usize) -> serde_json::Result<Vec<Entry>> {
        let mut decoder = serde_json::Deserializer::from_str(json);
        let entries = Budget::new(Limits { records, bytes })
            .list()
            .deserialize(&mut decoder)?;
        decoder.end()?;
        Ok(entries)
    }

    #[test]
    fn loose_history_entries_consume_storage_without_displacing_package_entries() {
        let mut budget = EntryBudget::new();
        for i in 0..MAX_ENTRIES {
            budget
                .reserve(i, "plugins/sample/data/item", false)
                .unwrap();
        }
        let name = format!("plugins/sample/.situate/history.git/objects/ff/{:038x}", 1);
        assert!(
            budget
                .reserve(MAX_ENTRIES, "plugins/sample/data/next", false)
                .is_err()
        );
        assert!(budget.reserve(MAX_ENTRIES, &name, true).is_err());
        assert!(
            budget
                .reserve(MAX_ENTRIES, &format!("{name}0"), false)
                .is_err()
        );
        budget.charge(MAX_BYTES - OBJECT_OVERHEAD).unwrap();
        budget.reserve(MAX_ENTRIES, &name, false).unwrap();
        assert!(budget.reserve(MAX_ENTRIES + 1, &name, false).is_err());
    }

    #[test]
    fn bounds_plugin_count_and_combined_file_bytes_during_decode() {
        let json = r#"[{"path":"plugins","bytes":null},{"bytes":[10],"path":"plugins/example/data/a"},{"path":"plugins/example/data/b","bytes":[255,0]}]"#;
        let entries = decode(json, 3, 3).unwrap();
        assert_eq!(entries[0].bytes, None);
        assert_eq!(entries[1].bytes.as_deref(), Some([10].as_slice()));
        assert_eq!(entries[2].bytes.as_deref(), Some([255, 0].as_slice()));
        assert!(decode(json, 2, 3).is_err());
        assert!(decode(json, 3, 2).is_err());

        let error = decode(r#"[{"path":"plugins"},false]"#, 1, 0).err().unwrap();
        assert!(error.to_string().contains("exceeds record or byte limits"));
    }
}
