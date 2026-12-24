//! The portable workspace header and the inventory for uninitialized workspaces.

use crate::{
    appearance, content, durable_storage, keyboard_shortcuts, localization, onboarding,
    plugins::scheduling::store::DEVICES_DIR, read_replies, workspace_identity,
};
use cap_fs_ext::{DirExt, FollowSymlinks, OpenOptionsFollowExt};
use cap_std::fs::{Dir, OpenOptions};
use serde::{Deserialize, Serialize};
use situate_host::fs as host;
use situate_migrations::{
    WORKSPACE_METADATA_FILE, WORKSPACE_METADATA_LIMIT, restore_portable_bootstrap,
    validate_portable_bootstrap,
};
use std::{
    collections::BTreeSet,
    io::{self, Read, Write},
    path::Path,
};

mod settings;
pub use settings::{ReadMerge, WorkspaceSettingsChange, confirm_settings, header_digests};

#[cfg(any(target_vendor = "apple", windows))]
mod assembly;
#[cfg(any(target_vendor = "apple", windows))]
pub(crate) use assembly::is_private_stage;
#[cfg(any(target_vendor = "apple", windows))]
pub use assembly::{
    CompleteWorkspace, InstallError, InstalledAdmission, InstalledWorkspace, NewWorkspaceFolder,
    WorkspaceReservation,
};

const MARKER: &str = ".situate";
const STAGED_MARKER: &str = ".portable-marker";
const WORKING_METHOD: &str = "working-method.md";
const MAX_NOTES: usize = 64;
const MAX_NOTE_BYTES: u64 = 64 * 1024;
const MAX_INVENTORY_BYTES: usize = 8 * 1024 * 1024;
const MAX_HEADER_BYTES: usize = 24 * 1024 * 1024;

#[derive(Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct WorkspaceHeader {
    version: u8,
    identity: String,
    compatibility: String,
    onboarding: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    localization: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    appearance: Option<String>,
    #[serde(
        default,
        rename = "keyboardShortcuts",
        skip_serializing_if = "Option::is_none"
    )]
    keyboard_shortcuts: Option<String>,
    #[serde(
        default,
        rename = "readReplies",
        skip_serializing_if = "Option::is_none"
    )]
    read_replies: Option<String>,
}

#[derive(Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Inventory {
    version: u32,
    identity: String,
    compatibility: String,
    notes: Vec<Note>,
}

#[derive(Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Note {
    path: String,
    text: String,
}

/// Check file types for named workspace records without taking ownership of unknown siblings.
/// The workspace lease must already exclude a running or interrupted migration.
pub fn validate_workspace_inventory(root: &Path) -> io::Result<()> {
    let root = std::path::absolute(root)?;
    let marker = open_root(&root)?.open_dir_nofollow(MARKER)?;
    for entry in marker.entries()? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        let canonical = name.to_ascii_lowercase();
        use cap_std::fs::FileType;
        let expected: fn(&FileType) -> bool = match canonical.as_str() {
            // Subtrees validated by their owning stores, or protected by the migration lease.
            "history.git"
            | "drafts"
            | content::portable_drafts::DETACHED
            | "plugins"
            | "conversations"
            | ".migrations"
            | DEVICES_DIR => FileType::is_dir,
            // Workspace records, device-local state, and owner locks.
            workspace_identity::FILE
            | WORKSPACE_METADATA_FILE
            | onboarding::FILE
            | localization::FILE
            | localization::LOCK
            | appearance::FILE
            | appearance::LOCK
            | keyboard_shortcuts::FILE
            | keyboard_shortcuts::LOCK
            | read_replies::FILE
            | WORKING_METHOD
            | "layout.json"
            | "chat-model.json"
            | "ai-settings.json"
            | "ai-connection.json"
            | "content.lock"
            | "layout.lock"
            | "conversations.lock"
            | "attachments.lock"
            | "native-onboarding.lock"
            | "plugin-state.lock"
            | "plugin-migration.lock"
            | "ai-settings.lock"
            | "ai-connection.lock" => FileType::is_file,
            // The content owner checks these against committed deletion preimages.
            name if content::git_snapshot::is_retained_delete_name(name) => {
                |kind| kind.is_file() || kind.is_dir()
            }
            _ => continue,
        };
        if name != canonical || !expected(&entry.file_type()?) {
            return Err(invalid("Invalid managed workspace entry"));
        }
    }
    Ok(())
}

/// Captures workspace identity, compatibility and onboarding records, even for a workspace
/// with history. The caller must capture all other domains separately from the same
/// closed, quiescent workspace; this record is not a complete inventory.
pub fn capture_header(root: &Path) -> io::Result<Vec<u8>> {
    capture_settings(root, WorkspaceHeader::read)
}

pub(crate) fn checkpoint_header(root: &Path) -> io::Result<Vec<u8>> {
    capture_settings(root, |marker| {
        let mut header = WorkspaceHeader::records(marker)?;
        // Local migration metadata can carry opaque extensions. Leave them
        // on disk; only the declared bootstrap fields belong in Git.
        let mut compatibility: serde_json::Value =
            serde_json::from_str(&header.compatibility).map_err(io::Error::other)?;
        if let Some(fields) = compatibility.as_object_mut() {
            let count = fields.len();
            fields.retain(|key, _| {
                matches!(
                    key.as_str(),
                    "minimumReaderEpoch" | "lastAppliedMigration" | "minimumAppVersion"
                )
            });
            if count != fields.len() {
                header.compatibility = compatibility.to_string();
            }
        }
        header.validate(None)?;
        Ok(header)
    })
}

fn capture_settings(
    root: &Path,
    read: fn(&Dir) -> io::Result<WorkspaceHeader>,
) -> io::Result<Vec<u8>> {
    let root = std::path::absolute(root)?;
    let first = open_root(&root)?;
    let marker = first.open_dir_nofollow(MARKER)?;
    let header = read(&marker)?;
    let second = open_root(&root)?;
    let current = second.open_dir_nofollow(MARKER)?;
    if identity(&first)? != identity(&second)?
        || identity(&marker)? != identity(&current)?
        || header != read(&current)?
    {
        return Err(invalid("Workspace header changed during capture"));
    }
    encode_header(&header)
}

fn encode_header(header: &WorkspaceHeader) -> io::Result<Vec<u8>> {
    let bytes = serde_json::to_vec(header).map_err(io::Error::other)?;
    if bytes.len() > MAX_HEADER_BYTES {
        return Err(invalid("Workspace header exceeds byte limit"));
    }
    Ok(bytes)
}

pub fn write_git_tree(repo: &git2::Repository, bytes: &[u8]) -> io::Result<git2::Oid> {
    if bytes.len() > MAX_HEADER_BYTES {
        return Err(invalid("Workspace header exceeds byte limit"));
    }
    let header: WorkspaceHeader =
        serde_json::from_slice(bytes).map_err(|_| invalid("Invalid workspace header"))?;
    header.validate(None)?;
    let records = [
        (workspace_identity::FILE, Some(header.identity)),
        (WORKSPACE_METADATA_FILE, Some(header.compatibility)),
        (onboarding::FILE, header.onboarding),
        (localization::FILE, header.localization),
        (appearance::FILE, header.appearance),
        (keyboard_shortcuts::FILE, header.keyboard_shortcuts),
        (read_replies::FILE, header.read_replies),
    ];
    crate::sync_git_snapshot::records::write(
        repo,
        records
            .iter()
            .filter_map(|(name, value)| value.as_ref().map(|record| (*name, record.as_bytes()))),
    )
}

pub fn read_git_tree(repo: &git2::Repository, id: git2::Oid) -> io::Result<Vec<u8>> {
    let mut records =
        crate::sync_git_snapshot::records::read(repo, id, 7, MAX_HEADER_BYTES, |name| {
            Some(match name {
                workspace_identity::FILE => workspace_identity::MAX_BYTES,
                WORKSPACE_METADATA_FILE => WORKSPACE_METADATA_LIMIT,
                onboarding::FILE => onboarding::MAX_BYTES,
                localization::FILE => localization::LIMIT,
                appearance::FILE | keyboard_shortcuts::FILE => appearance::LIMIT,
                read_replies::FILE => read_replies::LIMIT,
                _ => return None,
            } as usize)
        })?;
    let mut take = |name: &str| {
        records
            .remove(name)
            .map(String::from_utf8)
            .transpose()
            .map_err(|_| invalid("Invalid workspace record encoding"))
    };
    let header = WorkspaceHeader {
        version: 1,
        identity: take(workspace_identity::FILE)?
            .ok_or_else(|| invalid("Missing workspace identity"))?,
        compatibility: take(WORKSPACE_METADATA_FILE)?
            .ok_or_else(|| invalid("Missing workspace compatibility record"))?,
        onboarding: take(onboarding::FILE)?,
        localization: take(localization::FILE)?,
        appearance: take(appearance::FILE)?,
        keyboard_shortcuts: take(keyboard_shortcuts::FILE)?,
        read_replies: take(read_replies::FILE)?,
    };
    header.validate(None)?;
    encode_header(&header)
}

/// The private tree has an unpublished marker, and cannot be opened as a workspace.
#[derive(Debug)]
pub struct StagedWorkspaceHeader {
    tree: tempfile::TempDir,
    #[cfg(any(test, target_vendor = "apple", windows))]
    marker: Dir,
}

impl StagedWorkspaceHeader {
    pub fn path(&self) -> &Path {
        self.tree.path()
    }

    #[cfg(any(test, target_vendor = "apple", windows))]
    pub fn workspace_identity(&self) -> io::Result<String> {
        WorkspaceHeader::read(&self.marker)?.validate(None)
    }

    #[cfg(any(target_vendor = "apple", windows))]
    pub fn language(&self) -> io::Result<localization::Language> {
        let header = WorkspaceHeader::read(&self.marker)?;
        let defaults = localization::Preferences::initial("en", None, None, None);
        let (_, preferences, _) =
            localization::decode(header.localization.as_deref().map(str::as_bytes), &defaults)
                .map_err(io::Error::other)?;
        Ok(preferences.language)
    }
}

fn decode_header(bytes: &[u8], recipient_app: &str) -> io::Result<(WorkspaceHeader, String)> {
    if bytes.len() > MAX_HEADER_BYTES {
        return Err(invalid("Workspace header exceeds byte limit"));
    }
    let header: WorkspaceHeader =
        serde_json::from_slice(bytes).map_err(|_| invalid("Invalid workspace header"))?;
    let scope = header.validate(Some(recipient_app))?;
    Ok((header, scope))
}

#[cfg(any(test, target_vendor = "apple", windows))]
pub fn validate_header_identity(bytes: &[u8], recipient_app: &str) -> io::Result<String> {
    decode_header(bytes, recipient_app).map(|(_, scope)| scope)
}

/// Restores only the identity, compatibility and onboarding records. The remaining domains
/// must be validated and installed before publishing the workspace marker.
pub fn stage_header(
    bytes: &[u8],
    private_staging: &Path,
    recipient_app: &str,
) -> io::Result<StagedWorkspaceHeader> {
    let (header, scope) = decode_header(bytes, recipient_app)?;
    let stage = create_stage(private_staging)?;
    let root = open_root(stage.path())?;
    root.create_dir(STAGED_MARKER)?;
    let marker = host::open_workspace_stage(&root, STAGED_MARKER)?;
    write_markers(
        &marker,
        &header.identity,
        &header.compatibility,
        recipient_app,
    )?;
    if let Some(record) = &header.onboarding {
        onboarding::restore_portable_marker(&marker, record.as_bytes(), &scope)?;
    }
    for (name, record) in [
        (localization::FILE, &header.localization),
        (appearance::FILE, &header.appearance),
        (keyboard_shortcuts::FILE, &header.keyboard_shortcuts),
        (read_replies::FILE, &header.read_replies),
    ] {
        if let Some(record) = record {
            let mut options = OpenOptions::new();
            options
                .write(true)
                .create_new(true)
                .follow(FollowSymlinks::No);
            host::private_file_options(&mut options);
            let mut file = marker.open_with(name, &options)?;
            file.write_all(record.as_bytes())?;
            file.sync_all()?;
        }
    }
    if WorkspaceHeader::read(&marker)? != header {
        return Err(invalid("Workspace header staging verification failed"));
    }
    durable_storage::sync_directory(&marker)?;
    durable_storage::sync_directory(&root)?;
    Ok(StagedWorkspaceHeader {
        tree: stage,
        #[cfg(any(test, target_vendor = "apple", windows))]
        marker,
    })
}

impl WorkspaceHeader {
    fn read(marker: &Dir) -> io::Result<Self> {
        let header = Self::records(marker)?;
        header.validate(None)?;
        Ok(header)
    }

    fn records(marker: &Dir) -> io::Result<Self> {
        Ok(Self {
            version: 1,
            identity: read_record(
                marker,
                workspace_identity::FILE,
                workspace_identity::MAX_BYTES,
            )?,
            compatibility: read_record(marker, WORKSPACE_METADATA_FILE, WORKSPACE_METADATA_LIMIT)?,
            onboarding: read_optional_record(marker, onboarding::FILE, onboarding::MAX_BYTES)?,
            localization: read_optional_record(marker, localization::FILE, localization::LIMIT)?,
            appearance: read_optional_record(marker, appearance::FILE, appearance::LIMIT)?,
            read_replies: read_optional_record(marker, read_replies::FILE, read_replies::LIMIT)?,
            keyboard_shortcuts: read_optional_record(
                marker,
                keyboard_shortcuts::FILE,
                appearance::LIMIT,
            )?,
        })
    }

    fn validate(&self, recipient: Option<&str>) -> io::Result<String> {
        if self.version != 1 {
            return Err(invalid("Unsupported workspace header version"));
        }
        let scope = validate_markers(&self.identity, &self.compatibility, recipient)?;
        if let Some(record) = &self.onboarding {
            onboarding::validate_portable_record(record.as_bytes(), &scope)?;
        }
        if let Some(record) = &self.localization {
            if record.len() as u64 > localization::LIMIT {
                return Err(invalid("Workspace localization exceeds byte limit"));
            }
            localization::decode(
                Some(record.as_bytes()),
                &localization::Preferences::initial("en", None, None, None),
            )
            .map_err(|_| invalid("Invalid workspace localization record"))?;
        }
        if let Some(record) = &self.appearance {
            appearance::decode(Some(record.as_bytes()))
                .map_err(|_| invalid("Invalid workspace appearance record"))?;
        }
        if let Some(record) = &self.read_replies {
            if record.is_empty() {
                return Err(invalid("Empty read receipt record"));
            }
            read_replies::validate(record.as_bytes())?;
        }
        if let Some(record) = &self.keyboard_shortcuts {
            keyboard_shortcuts::validate_portable_record(record.as_bytes())
                .map_err(|_| invalid("Invalid workspace keyboard shortcuts record"))?;
        }
        Ok(scope)
    }
}

/// The caller must keep the source closed and quiescent throughout capture. Two
/// observations detect visible drift but are not an atomic filesystem snapshot.
/// Apart from known editor and system artifacts, any extra entry blocks capture.
pub fn capture(root: &Path) -> io::Result<Vec<u8>> {
    let root = std::path::absolute(root)?;
    let first = open_root(&root)?;
    let marker = first.open_dir_nofollow(MARKER)?;
    let inventory = scan(&first, MARKER, &marker)?;
    let second = open_root(&root)?;
    let second_marker = second.open_dir_nofollow(MARKER)?;
    if identity(&first)? != identity(&second)?
        || identity(&marker)? != identity(&second_marker)?
        || inventory != scan(&second, MARKER, &second_marker)?
    {
        return Err(io::Error::other(
            "Workspace changed during portable capture",
        ));
    }
    let bytes = serde_json::to_vec(&inventory).map_err(io::Error::other)?;
    if bytes.len() > MAX_INVENTORY_BYTES {
        return Err(invalid("Portable inventory exceeds byte limit"));
    }
    Ok(bytes)
}

/// Owns the reconstructed tree. Dropping it attempts cleanup; a process crash can
/// leave private files behind. This handle cannot publish or register the tree.
#[derive(Debug)]
pub struct StagedBootstrap(tempfile::TempDir);

impl StagedBootstrap {
    pub fn path(&self) -> &Path {
        self.0.path()
    }
}

/// Reconstructs local inventory bytes in a fresh temporary directory. The caller
/// must supply an existing private, stable, application-owned staging parent
/// outside all workspaces. No migration, Git initialization or admission runs.
pub fn reconstruct(
    bytes: &[u8],
    private_staging: &Path,
    recipient_app: &str,
) -> io::Result<StagedBootstrap> {
    if bytes.len() > MAX_INVENTORY_BYTES {
        return Err(invalid("Portable inventory exceeds byte limit"));
    }
    let mut inventory: Inventory =
        serde_json::from_slice(bytes).map_err(|_| invalid("Invalid portable inventory record"))?;
    inventory.validate(Some(recipient_app))?;
    inventory.sort_notes();
    write_stage(create_stage(private_staging)?, &inventory, recipient_app)
}

fn create_stage(private_staging: &Path) -> io::Result<tempfile::TempDir> {
    let parent = private_staging.canonicalize()?;
    for ancestor in crate::durable_storage::storage_ancestors(&parent)? {
        match ancestor.join(MARKER).symlink_metadata() {
            Ok(_) => return Err(invalid("Portable staging must be outside workspaces")),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    let mut builder = tempfile::Builder::new();
    builder.prefix(".portable-workspace-");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(std::fs::Permissions::from_mode(0o700));
    }
    builder.tempdir_in(parent)
}

fn write_stage(
    stage: tempfile::TempDir,
    inventory: &Inventory,
    recipient_app: &str,
) -> io::Result<StagedBootstrap> {
    let root = open_root(stage.path())?;
    root.create_dir(STAGED_MARKER)?;
    let marker = host::open_workspace_stage(&root, STAGED_MARKER)?;
    inventory.write_records(&root, &marker, recipient_app)?;
    if *inventory != scan(&root, STAGED_MARKER, &marker)? {
        return Err(invalid("Portable staging verification failed"));
    }
    durable_storage::sync_directory(&marker)?;
    // The marker makes a directory discoverable as a workspace. Publish it last,
    // only inside the isolated tree and only after every record is verified.
    host::publish_workspace_marker(&root, STAGED_MARKER, &marker)?;
    durable_storage::sync_directory(&root)?;
    Ok(StagedBootstrap(stage))
}

impl Inventory {
    fn sort_notes(&mut self) {
        self.notes.sort_unstable_by(|a, b| a.path.cmp(&b.path));
    }

    fn validate(&self, recipient: Option<&str>) -> io::Result<()> {
        if self.version != 1 || self.notes.len() > MAX_NOTES {
            return Err(invalid(
                "Unsupported portable inventory version or note count",
            ));
        }
        validate_markers(&self.identity, &self.compatibility, recipient)?;
        let mut names = BTreeSet::new();
        for note in &self.notes {
            if note.path != content::WORKING_METHOD_PATH && !valid_note_name(&note.path) {
                return Err(invalid("Unsupported portable note path"));
            }
            if !names.insert(note.path.to_ascii_lowercase()) {
                return Err(invalid("Duplicate portable note path"));
            }
            if note.text.len() as u64 > MAX_NOTE_BYTES
                || !matches!(
                    content::classify_file(note.text.as_bytes())?,
                    content::FileContent::Text(_)
                )
            {
                return Err(invalid("Unsupported portable note content"));
            }
        }
        Ok(())
    }

    fn write_records(&self, root: &Dir, marker: &Dir, recipient: &str) -> io::Result<()> {
        write_markers(marker, &self.identity, &self.compatibility, recipient)?;
        for note in &self.notes {
            let (dir, filename) = if note.path == content::WORKING_METHOD_PATH {
                (marker, WORKING_METHOD)
            } else {
                (root, note.path.as_str())
            };
            content::restore_unversioned_text(dir, filename, &note.text)
                .map_err(io::Error::other)?;
        }
        Ok(())
    }
}

fn validate_markers(
    identity: &str,
    compatibility: &str,
    recipient: Option<&str>,
) -> io::Result<String> {
    let id = workspace_identity::validate(identity.as_bytes())
        .ok_or_else(|| invalid("Unsupported workspace identity record"))?;
    validate_portable_bootstrap(compatibility.as_bytes(), recipient)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    Ok(id)
}

fn write_markers(
    marker: &Dir,
    identity: &str,
    compatibility: &str,
    recipient: &str,
) -> io::Result<()> {
    workspace_identity::restore_marker(marker, identity.as_bytes())?;
    restore_portable_bootstrap(marker, compatibility.as_bytes(), recipient)
        .map_err(io::Error::other)
}

fn scan(root: &Dir, marker_name: &str, marker: &Dir) -> io::Result<Inventory> {
    let mut notes = Vec::new();
    for entry in marker.entries()? {
        let entry = entry?;
        if marker_name == MARKER && crate::ignored_files::local_artifact(&entry)? {
            continue;
        }
        match entry.file_name().to_str() {
            Some(workspace_identity::FILE | WORKSPACE_METADATA_FILE) => {}
            Some(WORKING_METHOD) => notes.push(Note {
                path: content::WORKING_METHOD_PATH.into(),
                text: read_record(marker, WORKING_METHOD, MAX_NOTE_BYTES)?,
            }),
            _ => return Err(invalid("Workspace has unsupported managed state")),
        }
    }
    let marker_identity = identity(marker)?;
    let mut found_marker = false;
    for entry in root.entries()? {
        let entry = entry?;
        if marker_name == MARKER && crate::ignored_files::local_artifact(&entry)? {
            continue;
        }
        let name = entry.file_name();
        let name = name
            .to_str()
            .ok_or_else(|| invalid("Unsupported workspace path"))?;
        if name == marker_name {
            if identity(&root.open_dir_nofollow(name)?)? != marker_identity {
                return Err(invalid("Workspace marker changed during capture"));
            }
            found_marker = true;
            continue;
        }
        if notes.len() == MAX_NOTES || !valid_note_name(name) {
            return Err(invalid(
                "Workspace has unsupported content or exceeds note limit",
            ));
        }
        notes.push(Note {
            path: name.into(),
            text: read_record(root, name, MAX_NOTE_BYTES)?,
        });
    }
    if !found_marker {
        return Err(invalid("Workspace marker is missing"));
    }
    let mut inventory = Inventory {
        version: 1,
        identity: read_record(
            marker,
            workspace_identity::FILE,
            workspace_identity::MAX_BYTES,
        )?,
        compatibility: read_record(marker, WORKSPACE_METADATA_FILE, WORKSPACE_METADATA_LIMIT)?,
        notes,
    };
    inventory.validate(None)?;
    inventory.sort_notes();
    Ok(inventory)
}

fn valid_note_name(name: &str) -> bool {
    if name.len() > 128
        || !name
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphanumeric)
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b" _.-".contains(&b))
        || !content::validate_portable_path(name).is_ok_and(|parts| parts.len() == 1)
    {
        return false;
    }
    let lower = name.to_ascii_lowercase();
    let stem = lower.split('.').next().unwrap_or_default().trim_end();
    (lower.ends_with(".md") || lower.ends_with(".markdown"))
        && !matches!(stem, "con" | "prn" | "aux" | "nul")
        && !["com", "lpt"].iter().any(|prefix| {
            stem.strip_prefix(prefix)
                .is_some_and(|tail| tail.len() == 1 && tail.as_bytes()[0].is_ascii_digit())
        })
}

fn read_optional_record(dir: &Dir, name: &str, limit: u64) -> io::Result<Option<String>> {
    match dir.symlink_metadata(name) {
        Ok(_) => read_record(dir, name, limit).map(Some),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn read_record(dir: &Dir, name: &str, limit: u64) -> io::Result<String> {
    let regular = |metadata: cap_std::fs::Metadata| {
        if metadata.is_file() && metadata.len() <= limit && !host::executable(&metadata) {
            Ok(())
        } else {
            Err(invalid(
                "Portable record is not a bounded non-executable regular file",
            ))
        }
    };
    regular(dir.symlink_metadata(name)?)?;
    let mut options = OpenOptions::new();
    options.read(true).follow(FollowSymlinks::No);
    host::nonblocking_file_options(&mut options);
    let file = dir.open_with(name, &options)?;
    regular(file.metadata()?)?;
    let mut text = String::new();
    file.take(limit + 1).read_to_string(&mut text)?;
    if text.len() as u64 > limit {
        return Err(invalid("Portable record exceeds byte limit"));
    }
    Ok(text)
}

fn open_root(path: &Path) -> io::Result<Dir> {
    let parent = path
        .parent()
        .ok_or_else(|| invalid("Invalid workspace root"))?;
    let name = path
        .file_name()
        .ok_or_else(|| invalid("Invalid workspace root"))?;
    durable_storage::open_sync_storage_parent(parent)?.open_dir_nofollow(name)
}

fn identity(dir: &Dir) -> io::Result<same_file::Handle> {
    same_file::Handle::from_file(dir.try_clone()?.into_std_file())
}

fn invalid(reason: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, reason)
}

#[cfg(test)]
mod tests;
