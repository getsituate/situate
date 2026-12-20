use super::*;
use crate::content::git_worktree;
use cap_std::fs::MetadataExt;
use git2::IndexEntry;
use same_file::Handle;
use std::{collections::BTreeSet, path::Path};

/// The index belongs to the validated session, never to the folder being opened.
/// A copied or restored workspace starts with no trusted index entries.
pub(super) struct Worktree {
    repo: Repository,
    root: Handle,
}

impl Worktree {
    pub(super) fn open(storage: &Storage, root: &Dir, stage: &Path) -> io::Result<Self> {
        let handle = Handle::from_file(root.try_clone()?.into_std_file())?;
        // A reconstruction stage is itself the marker, not a workspace root.
        let marker = Handle::from_file(storage.dir.try_clone()?.into_std_file())?;
        let path = if Handle::from_path(&storage.location)? == marker {
            storage.location.join("conversations")
        } else {
            storage.location.join(".situate/conversations")
        };
        if Handle::from_path(&path)? != handle {
            return Err(invalid());
        }

        std::fs::write(
            stage.join("info/attributes"),
            b"* -text -ident -filter -working-tree-encoding\n",
        )?;
        let repo = git_worktree::open(stage, &path).map_err(io::Error::other)?;
        Ok(Self { repo, root: handle })
    }

    pub(super) fn matches(&self, root: &Dir) -> io::Result<bool> {
        Ok(
            self.root == Handle::from_file(root.try_clone()?.into_std_file())?
                && self.root == Handle::from_path(self.repo.workdir().ok_or_else(invalid)?)?,
        )
    }

    pub(super) fn index(&self) -> io::Result<git2::Index> {
        self.repo.index().map_err(io::Error::other)
    }

    // An attached index checks for a blob per file. A physical journal can span
    // many Git pages, so stage its ID detached instead of duplicating its bytes.
    pub(super) fn take_index(&self) -> io::Result<git2::Index> {
        let index = self.index()?;
        self.set_index(&mut git2::Index::new().map_err(io::Error::other)?)?;
        Ok(index)
    }

    pub(super) fn set_index(&self, index: &mut git2::Index) -> io::Result<()> {
        self.repo.set_index(index).map_err(io::Error::other)
    }

    pub(super) fn changes(&self) -> io::Result<BTreeSet<String>> {
        let mut options = git_worktree::status_options();
        let status = self
            .repo
            .diff_index_to_workdir(Some(&self.index()?), Some(&mut options))
            .map_err(io::Error::other)?;
        let mut ids = BTreeSet::new();
        for change in status.deltas() {
            if change.status() == git2::Delta::Unreadable {
                return Err(invalid());
            }
            let file = change.new_file();
            let path = file.path().and_then(Path::to_str).ok_or_else(invalid)?;
            if let Some((id, "archive.json" | "metadata.json" | "history.jsonl")) =
                path.split_once('/')
            {
                validate_portable_id(id)?;
                ids.insert(id.to_owned());
            }
        }
        Ok(ids)
    }
}

fn entry(dir: &Dir, id: &str, name: &str) -> io::Result<IndexEntry> {
    let file = dir.symlink_metadata(name)?;
    if !file.is_file() || situate_host::fs::executable(&file) || file.nlink() != 1 {
        return Err(invalid());
    }
    Ok(git_worktree::entry(
        &format!("{id}/{name}"),
        &file,
        Oid::ZERO_SHA1,
        FILE,
    ))
}

fn entries_for_chat(root: &Dir, id: &str) -> io::Result<Vec<IndexEntry>> {
    use cap_fs_ext::DirExt;
    let dir = root.open_dir_nofollow(id)?;
    let mut files = vec![
        entry(&dir, id, "metadata.json")?,
        entry(&dir, id, "history.jsonl")?,
    ];
    match entry(&dir, id, "archive.json") {
        Ok(archive) => files.push(archive),
        Err(error) if error.kind() == io::ErrorKind::NotFound => (),
        Err(error) => return Err(error),
    }
    Ok(files)
}

pub(super) fn stage(
    index: &mut git2::Index,
    root: &Dir,
    id: &str,
    remaining: &mut usize,
    write: impl FnOnce(&mut Chat, &mut sha1collisiondetection::Sha1CD) -> io::Result<()>,
) -> io::Result<()> {
    let mut files = entries_for_chat(root, id)?;
    let mut chat = Chat::read(root, id, remaining)?;
    files[0].id =
        Oid::hash_object(ObjectType::Blob, chat.metadata.as_bytes()).map_err(io::Error::other)?;
    if let Some(value) = chat.archive {
        files.get_mut(2).ok_or_else(invalid)?.id =
            Oid::hash_object(ObjectType::Blob, boolean(value)).map_err(io::Error::other)?;
    }
    // Git status compares one physical journal, even when the commit needs
    // several bounded blobs. Hash the bytes already flowing to the page writer.
    let mut digest = sha1collisiondetection::Sha1CD::default();
    digest.update(format!("blob {}\0", chat.length));
    write(&mut chat, &mut digest)?;
    files[1].id =
        Oid::from_bytes(&digest.finalize_cd().map_err(|_| invalid())?).map_err(io::Error::other)?;
    let after = entries_for_chat(root, id)?;
    if after.len() != files.len()
        || files.iter().zip(after).any(|(a, b)| {
            a.id.is_zero()
                || a.ctime != b.ctime
                || a.mtime != b.mtime
                || a.ino != b.ino
                || a.file_size != b.file_size
        })
    {
        return Err(io::ErrorKind::WouldBlock.into());
    }
    if files.len() == 2 {
        let path = format!("{id}/archive.json");
        if index.get_path(Path::new(&path), 0).is_some() {
            index
                .remove_path(Path::new(&path))
                .map_err(io::Error::other)?;
        }
    }
    for file in files {
        index.add(&file).map_err(io::Error::other)?;
    }
    Ok(())
}
