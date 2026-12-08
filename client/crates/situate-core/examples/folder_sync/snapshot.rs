use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    io::{self, Write},
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
};

use cap_std::{ambient_authority, fs::Dir};
use situate_core::{
    ai_storage::Storage,
    content::ContentStore,
    sync_portable_conversations,
    sync_portable_inventory::{capture_header, validate_workspace_inventory},
    workspaces,
};
use situate_host::fs::rename_noreplace;

pub(super) type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

type Tree = BTreeMap<PathBuf, Entry>;

#[derive(Debug, Eq, PartialEq)]
enum Entry {
    Directory,
    File { bytes: Vec<u8>, executable: bool },
}

#[derive(Debug, Default, Eq, PartialEq)]
pub(super) struct Snapshot {
    header: Tree,
    files: Tree,
    chats: Tree,
}

pub(super) struct Selection<'a> {
    header: &'a Tree,
    files: &'a Tree,
    chats: &'a Tree,
}

impl Snapshot {
    pub(super) fn capture(workspace: &Path, scratch: &Path) -> Result<Self> {
        let lease = situate_migrations::lock_current_exclusively(workspace)?;
        let first = Self::read(workspace)?;
        validate_workspace(workspace, scratch)?;
        if first != Self::read(workspace)? {
            return Err("The workspace changed during capture".into());
        }
        lease.validate()?;
        Ok(first)
    }

    fn read(root: &Path) -> Result<Self> {
        require_directory(root)?;
        require_directory(&root.join(".situate"))?;
        let mut snapshot = Self::default();
        for entry in fs::read_dir(root)? {
            let entry = entry?;
            if entry.file_name() != ".situate" {
                read_entry(root, &entry.path(), &mut snapshot.files)?;
            }
        }
        for entry in fs::read_dir(root.join(".situate"))? {
            let entry = entry?;
            let name = entry.file_name();
            let path = entry.path();
            match name.to_str() {
                Some("workspace.json" | "migrations.json") => {
                    read_entry(root, &path, &mut snapshot.header)?;
                }
                Some("history.git") => read_entry(root, &path, &mut snapshot.files)?,
                Some("conversations") => read_entry(root, &path, &mut snapshot.chats)?,
                Some(name)
                    if name.starts_with("attachment-")
                        && (name.ends_with(".json") || name.ends_with(".bin")) =>
                {
                    read_entry(root, &path, &mut snapshot.chats)?;
                }
                Some(".migrations") => require_directory(&path)?,
                Some("drafts") if entry.file_type()?.is_dir() => {
                    if fs::read_dir(path)?.next().is_some() {
                        return Err("File drafts are not supported".into());
                    }
                }
                Some(
                    "content.lock" | "conversations.lock" | "attachments.lock" | "layout.json",
                ) if entry.file_type()?.is_file() => {}
                _ => return Err("Unsupported entry in .situate".into()),
            }
        }
        Ok(snapshot)
    }

    pub(super) fn all(&self) -> Selection<'_> {
        Selection {
            header: &self.header,
            files: &self.files,
            chats: &self.chats,
        }
    }

    pub(super) fn reconcile<'a>(
        base: &'a Self,
        left: &'a Self,
        right: &'a Self,
    ) -> Result<Selection<'a>> {
        if base.header != left.header || base.header != right.header {
            return Err("Workspace headers differ".into());
        }
        Ok(Selection {
            header: &base.header,
            files: choose(&base.files, &left.files, &right.files)
                .ok_or("Both copies changed files or file history")?,
            chats: choose(&base.chats, &left.chats, &right.chats)
                .ok_or("Both copies changed conversations or attachments")?,
        })
    }
}

fn choose<'a>(base: &Tree, left: &'a Tree, right: &'a Tree) -> Option<&'a Tree> {
    if left == right || right == base {
        Some(left)
    } else if left == base {
        Some(right)
    } else {
        None
    }
}

impl Selection<'_> {
    pub(super) fn transfer(&self, parent: &Path, name: &str) -> Result<PathBuf> {
        let incoming = tempfile::tempdir_in(parent)?;
        let path = incoming.path();
        self.receive_files(path)?;
        write_tree(path, self.chats)?;
        self.publish_received(parent, path, name)
    }

    pub(super) fn receive_files(&self, path: &Path) -> io::Result<()> {
        fs::create_dir(path.join(".situate"))?;
        write_tree(path, self.header)?;
        write_tree(path, self.files)
    }

    pub(super) fn publish_received(
        &self,
        parent: &Path,
        incoming: &Path,
        name: &str,
    ) -> Result<PathBuf> {
        let received = Snapshot::read(incoming)?;
        if &received.header != self.header
            || &received.files != self.files
            || &received.chats != self.chats
        {
            return Err("Incomplete or changed workspace transfer".into());
        }
        fs::create_dir(incoming.join(".situate/drafts"))?;
        File::create_new(incoming.join(".situate/content.lock"))?.sync_all()?;
        {
            let lease = situate_migrations::prepare(incoming)?;
            validate_workspace(incoming, parent)?;
            lease.validate()?;
        }
        if Snapshot::read(incoming)? != received {
            return Err("Workspace data changed during validation".into());
        }
        flush_directories(incoming)?;
        let dir = Dir::open_ambient_dir(parent, ambient_authority())?;
        let staged_name = incoming
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or("Invalid incoming folder name")?;
        rename_noreplace(&dir, staged_name, &dir, name)?;
        File::open(parent)?.sync_all()?;
        Ok(parent.join(name))
    }
}

fn validate_workspace(workspace: &Path, scratch: &Path) -> Result<()> {
    let location = workspaces::inspect(workspace)?;
    validate_workspace_inventory(workspace)?;
    capture_header(workspace)?;
    let files = ContentStore::open_existing_history(workspace, &workspace.join(".situate"))?;
    files.select_git_history(workspace, scratch)?;
    let storage = Storage::open(workspace, &location.id)?;
    sync_portable_conversations::capture(&storage)?;
    Ok(())
}

fn require_directory(path: &Path) -> io::Result<()> {
    if !fs::symlink_metadata(path)?.is_dir() {
        return Err(io::Error::other("Expected a regular directory"));
    }
    Ok(())
}

fn read_entry(root: &Path, path: &Path, tree: &mut Tree) -> Result<()> {
    let key = path.strip_prefix(root)?.to_path_buf();
    let metadata = fs::symlink_metadata(path)?;
    if metadata.is_dir() {
        tree.insert(key, Entry::Directory);
        for child in fs::read_dir(path)? {
            read_entry(root, &child?.path(), tree)?;
        }
    } else if metadata.is_file() {
        tree.insert(
            key,
            Entry::File {
                bytes: fs::read(path)?,
                executable: metadata.permissions().mode() & 0o111 != 0,
            },
        );
    } else {
        return Err("Only regular files and directories can be transferred".into());
    }
    Ok(())
}

fn write_tree(root: &Path, tree: &Tree) -> io::Result<()> {
    for (name, entry) in tree {
        let path = root.join(name);
        match entry {
            Entry::Directory => fs::create_dir(path)?,
            Entry::File { bytes, executable } => {
                let mut file = OpenOptions::new()
                    .create_new(true)
                    .write(true)
                    .mode(if *executable { 0o700 } else { 0o600 })
                    .open(path)?;
                file.write_all(bytes)?;
                file.sync_all()?;
            }
        }
    }
    Ok(())
}

fn flush_directories(root: &Path) -> io::Result<()> {
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            flush_directories(&entry.path())?;
        }
    }
    File::open(root)?.sync_all()
}
