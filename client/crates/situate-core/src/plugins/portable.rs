use super::*;
use crate::{
    durable_storage::sync_directory,
    portable_json::{Budget, Limits, Record, field},
};
use cap_fs_ext::DirExt;
use serde::de::{DeserializeSeed, Error as _, MapAccess};
use std::{collections::BTreeMap, io::Write};

use super::{portable_history as history, scheduling::store::DEVICES_DIR};

const MAX_ENTRIES: usize = 8192;
const MAX_BYTES: usize = 12 * 1024 * 1024;
const MAX_INFLATED: usize = 64 * 1024 * 1024;
const MAX_FILE: u64 = 2 * MAX_TEXT;

#[derive(Serialize, PartialEq, Eq)]
struct Entry {
    path: String,
    bytes: Option<Vec<u8>>,
}

#[derive(Serialize, PartialEq, Eq)]
#[serde(transparent)]
pub(crate) struct Records(Vec<Entry>);

impl<'de> Deserialize<'de> for Records {
    fn deserialize<D: serde::Deserializer<'de>>(decoder: D) -> Result<Self, D::Error> {
        Budget::new(Limits {
            records: MAX_ENTRIES,
            bytes: MAX_BYTES,
        })
        .list()
        .deserialize(decoder)
        .map(Self)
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
    pub(crate) fn capture(root: &Path) -> io::Result<Self> {
        let root = storage::workspace(&std::path::absolute(root)?).map_err(io::Error::other)?;
        let marker = root.open_dir_nofollow(".situate")?;
        let mut plugins = false;
        for entry in marker.entries()? {
            let entry = entry?;
            if let Some(name) = entry.file_name().to_str() {
                if name == DEVICES_DIR && entry.file_type()?.is_dir() {
                    continue;
                }
                let folded = name.to_ascii_lowercase();
                if folded == "plugins" {
                    if name != "plugins" {
                        return Err(invalid("Unclassified plugin state"));
                    }
                    plugins = true;
                }
                if (folded.starts_with("plugin-") || folded == DEVICES_DIR)
                    && !matches!(name, "plugin-state.lock" | "plugin-migration.lock")
                {
                    return Err(invalid("Unclassified workspace plugin state"));
                }
            }
        }
        let mut records = Self(vec![]);
        if plugins {
            let required = marker.open_dir_nofollow("plugins")?;
            records.0.push(Entry {
                path: "plugins".into(),
                bytes: None,
            });
            let mut remaining = MAX_BYTES;
            scan(&required, "plugins", &mut records.0, &mut remaining)?;
            records.0.sort_unstable_by(|a, b| a.path.cmp(&b.path));
        }
        Ok(records)
    }

    pub(crate) fn validate(&self) -> io::Result<()> {
        self.validate_with_source_history(|_, _, _, _| Ok(()))
    }

    pub(crate) fn validate_with_source_history(
        &self,
        mut inspect: impl FnMut(&str, &str, &git2::Repository, git2::Oid) -> io::Result<()>,
    ) -> io::Result<()> {
        let mut files = BTreeMap::new();
        let mut folded = HashSet::new();
        let mut bytes = 0usize;
        let mut previous = "";
        for Entry { path, bytes: data } in &self.0 {
            let kind = classify(path, data.is_none())?;
            if matches!(kind, Kind::Local | Kind::Lock)
                || path.as_str() <= previous
                || !folded.insert(path.to_ascii_lowercase())
                || files.len() == MAX_ENTRIES
                || path
                    .rsplit_once('/')
                    .is_some_and(|(parent, _)| files.get(parent) != Some(&None))
            {
                return Err(invalid("Invalid portable plugin entries"));
            }
            if let Some(data) = data {
                bytes = bytes.saturating_add(data.len());
                if data.len() as u64 > MAX_FILE || bytes > MAX_BYTES {
                    return Err(invalid("Portable plugin storage exceeds limits"));
                }
            }
            files.insert(path.as_str(), data.as_deref());
            previous = path;
        }
        validate_records(&files, &mut inspect)
    }

    pub(crate) fn write_to_fresh_stage(&self, stage: &Dir) -> io::Result<()> {
        for Entry { path, bytes } in &self.0 {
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
                parent.create_dir(name)?;
                if path.ends_with("/.situate/history.git") {
                    write(&parent, "content.lock", b"")?;
                }
                sync_directory(&parent.open_dir_nofollow(name)?)?;
            }
            sync_directory(&parent)?;
        }
        Ok(())
    }
}

fn validate_records(
    files: &Entries<'_>,
    inspect: &mut impl FnMut(&str, &str, &git2::Repository, git2::Oid) -> io::Result<()>,
) -> io::Result<()> {
    let mut inflated = MAX_INFLATED;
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
    for (&path, &bytes) in files {
        if bytes.is_none() && path.ends_with("/.situate/history.git") {
            let scope = match path.split('/').nth(2) {
                Some("config" | "data") => history::Scope::Text,
                Some("drafts") => history::Scope::Draft,
                _ => history::Scope::Source,
            };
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
    remaining: &mut usize,
) -> io::Result<()> {
    for entry in dir.entries()? {
        let name = entry?
            .file_name()
            .into_string()
            .map_err(|_| invalid("Unclassified plugin path"))?;
        let metadata = dir.symlink_metadata(&name)?;
        if !(metadata.is_dir() || metadata.is_file()) || metadata.is_symlink() {
            return Err(invalid("Not a regular plugin file or directory"));
        }
        let path = format!("{prefix}/{name}");
        match classify(&path, metadata.is_dir())? {
            Kind::Local if name == "credentials.json" => continue,
            Kind::Local => {
                if read(dir, &name, 8)? != b"complete" {
                    return Err(invalid("Plugin credential migration is not complete"));
                }
                continue;
            }
            Kind::Lock if metadata.len() == 0 => continue,
            Kind::Lock => return Err(invalid("Unrecognized plugin history lock")),
            _ => {}
        }
        if records.len() >= MAX_ENTRIES {
            return Err(invalid("Too many plugin entries"));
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
            scan(&dir.open_dir_nofollow(&name)?, &path, records, remaining)?;
        } else {
            #[cfg(unix)]
            {
                use cap_std::fs::MetadataExt;
                if !path.contains("/.situate/history.git/") && metadata.mode() & 0o7111 != 0 {
                    return Err(invalid("Unsupported plugin file mode"));
                }
            }
            let bytes = read(dir, &name, MAX_FILE.min(*remaining as u64))?;
            *remaining -= bytes.len();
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
