use super::*;
use crate::content::git_worktree;
use crate::conversation_history::portable::checked_record;
use cap_fs_ext::DirExt;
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

    pub(super) fn changes(&self, root: &Dir) -> io::Result<BTreeSet<String>> {
        let mut options = git_worktree::status_options();
        let index = self.index()?;
        let status = self
            .repo
            .diff_index_to_workdir(Some(&index), Some(&mut options))
            .map_err(io::Error::other)?;
        let mut ids = BTreeSet::new();
        for change in status.deltas() {
            if change.status() == git2::Delta::Unreadable {
                return Err(invalid());
            }
            let file = change.new_file();
            let path = file.path().and_then(Path::to_str).ok_or_else(invalid)?;
            if let Some((id, name @ ("archive.json" | "metadata.json" | "history.jsonl"))) =
                path.split_once('/')
            {
                validate_portable_id(id)?;
                // Windows status includes metadata matches: a same-size edit can restore mtime.
                if change.status() == git2::Delta::Unmodified {
                    let expected = index.get_path(Path::new(path), 0).ok_or_else(invalid)?;
                    let dir = root.open_dir_nofollow(id)?;
                    let mut record = checked_record(&dir, name)?.ok_or_else(invalid)?;
                    let size = record.metadata()?.len();
                    if size == u64::from(expected.file_size)
                        && crate::content::git_snapshot::hash_working_file(&mut record, size)
                            .map_err(io::Error::other)?
                            == expected.id
                    {
                        continue;
                    }
                }
                ids.insert(id.to_owned());
            }
        }
        Ok(ids)
    }
}

struct Entry {
    index: IndexEntry,
    stamp: ChangeStamp,
}

fn entry(dir: &Dir, id: &str, name: &str) -> io::Result<Entry> {
    let (stamp, file) = record_stamp(dir, name)?.ok_or(io::ErrorKind::NotFound)?;
    Ok(Entry {
        index: git_worktree::entry(&format!("{id}/{name}"), &file, Oid::ZERO_SHA1, FILE),
        stamp,
    })
}

fn entries_for_chat(root: &Dir, id: &str) -> io::Result<Vec<Entry>> {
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
    files[0].index.id =
        Oid::hash_object(ObjectType::Blob, chat.metadata.as_bytes()).map_err(io::Error::other)?;
    if let Some(value) = chat.archive {
        files.get_mut(2).ok_or_else(invalid)?.index.id =
            Oid::hash_object(ObjectType::Blob, boolean(value)).map_err(io::Error::other)?;
    }
    // Git status compares one physical journal, even when the commit needs
    // several bounded blobs. Hash the bytes already flowing to the page writer.
    let mut digest = sha1collisiondetection::Sha1CD::default();
    digest.update(format!("blob {}\0", chat.length));
    write(&mut chat, &mut digest)?;
    files[1].index.id =
        Oid::from_bytes(&digest.finalize_cd().map_err(|_| invalid())?).map_err(io::Error::other)?;
    let after = entries_for_chat(root, id)?;
    if after.len() != files.len()
        || files.iter().zip(after).any(|(a, b)| {
            a.index.id.is_zero() || a.stamp != b.stamp || a.index.file_size != b.index.file_size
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
        index.add(&file.index).map_err(io::Error::other)?;
    }
    Ok(())
}
