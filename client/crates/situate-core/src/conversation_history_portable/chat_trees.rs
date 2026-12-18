use super::*;
use crate::{content::GitHistoryReader, conversation_history::portable::identities};
use std::sync::Mutex;

#[path = "worktree.rs"]
mod worktree;

/// The private Git index and scratch objects cannot authorize a workspace update.
#[derive(Clone, Default)]
pub struct ChatTrees(Arc<Mutex<Option<Index>>>);

struct Index {
    snapshot: ChatSnapshot,
    worktree: Option<worktree::Worktree>,
    images: BTreeMap<String, [Stamp; 2]>,
    directory: Option<(u64, u64, i64, i64, u32)>,
    limit: u64,
    allocated: u64,
}

#[derive(Clone)]
pub struct ChatSnapshot {
    objects: Arc<tempfile::TempDir>,
    backing: Option<Arc<(GitHistoryReader, Dir)>>,
    pub(crate) tree: Oid,
    pub(crate) verified: Arc<VerifiedChats>,
    digest: [u8; 32],
    pub(crate) length: u64,
    pub(crate) git: bool,
}

#[derive(PartialEq, Eq)]
struct Stamp {
    identity: (u64, u64, i64, i64, u32),
    modified: std::time::SystemTime,
    length: u64,
}

impl Stamp {
    fn read(dir: &Dir, name: &str) -> io::Result<Self> {
        use cap_std::fs::MetadataExt;
        let file = dir.symlink_metadata(name)?;
        if !file.is_file() || situate_host::fs::executable(&file) || file.nlink() != 1 {
            return Err(invalid());
        }
        Ok(Self {
            identity: situate_host::fs::file_change_identity(&file)
                .ok_or(io::ErrorKind::Unsupported)?,
            modified: file.modified()?.into_std(),
            length: file.len(),
        })
    }
}

fn image_input(storage: &Storage, id: &str) -> io::Result<[Stamp; 2]> {
    Ok([
        Stamp::read(&storage.dir, &format!("attachment-{id}.json"))?,
        Stamp::read(&storage.dir, &format!("attachment-{id}.bin"))?,
    ])
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Output {
    Stream,
    Digest,
    Git,
}

impl<'a> Store<'a> {
    fn resume(repo: &'a Repository, prior: Option<&Index>) -> io::Result<Self> {
        let Some(old) = prior else {
            return Self::new(repo);
        };
        let mut root = entries(repo, old.snapshot.tree, 3)?;
        let mut directory = |name, count| {
            if count == 0 {
                return builder(repo);
            }
            let oid = take(&mut root, name, DIR)?;
            // Seed libgit2 with the entire checked directory. Reinserting each
            // child separately also looks up every unchanged object on disk.
            let length = size(repo, oid, ObjectType::Tree, count * (64 + 28))?;
            let db = repo.odb().map_err(io::Error::other)?;
            let raw = db.read(oid).map_err(io::Error::other)?;
            if raw.data().len() != length
                || Oid::hash_object(ObjectType::Tree, raw.data()).map_err(io::Error::other)? != oid
            {
                return Err(invalid());
            }
            let tree = repo.find_tree(oid).map_err(io::Error::other)?;
            if tree.len() != count {
                return Err(invalid());
            }
            repo.treebuilder(Some(&tree)).map_err(io::Error::other)
        };
        Ok(Self {
            repo,
            root: builder(repo)?,
            chats: directory("chats", old.snapshot.verified.chats.len())?,
            attachments: directory("attachments", old.images.len())?,
        })
    }
}

impl ChatTrees {
    #[cfg(test)]
    pub(crate) fn tracked_files(&self) -> Vec<String> {
        self.0
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .worktree
            .as_ref()
            .unwrap()
            .index()
            .unwrap()
            .iter()
            .map(|file| String::from_utf8(file.path).unwrap())
            .collect()
    }

    pub fn capture(
        &self,
        storage: &Storage,
        out: impl Write,
        limit: u64,
    ) -> io::Result<ChatSnapshot> {
        self.project(storage, out, limit, Output::Stream)
    }

    pub fn snapshot(&self, storage: &Storage, limit: u64) -> io::Result<ChatSnapshot> {
        self.project(storage, io::sink(), limit, Output::Digest)
    }

    pub fn git_snapshot(&self, storage: &Storage, limit: u64) -> io::Result<ChatSnapshot> {
        self.project(storage, io::sink(), limit, Output::Git)
    }

    fn project(
        &self,
        storage: &Storage,
        out: impl Write,
        limit: u64,
        output: Output,
    ) -> io::Result<ChatSnapshot> {
        let mut slot = self.0.lock().map_err(|_| invalid())?;
        let root = portable_root(storage)?;
        let directory = root
            .as_ref()
            .map(|dir| {
                situate_host::fs::file_change_identity(&dir.dir_metadata()?).ok_or_else(invalid)
            })
            .transpose()?;
        let mut prior = slot.take().filter(|old| old.allocated < limit);
        if let Some(old) = &prior {
            match (&old.worktree, &root) {
                (Some(worktree), Some(dir)) if worktree.matches(dir)? => (),
                (None, None) => (),
                _ => prior = None,
            }
        }
        // Git does not track empty directories. Check membership on initial
        // binding and after structural changes, not for individual messages.
        let mut ids = None;
        let mut identities = identities::Identities::default();
        if let Some(dir) = &root {
            let aliases = match dir.symlink_metadata(identities::ALIASES) {
                Ok(_) => true,
                Err(error) if error.kind() == io::ErrorKind::NotFound => false,
                Err(error) => return Err(error),
            };
            if aliases || prior.as_ref().is_none_or(|old| old.directory != directory) {
                let names = portable_ids(dir, MAX_CONVERSATIONS)?;
                identities = identities::Identities::read(dir, &names)?;
                ids = Some(names);
            }
        }
        if identities.is_mapped() {
            prior = None;
        }
        let mut changes = match prior.as_ref().and_then(|old| old.worktree.as_ref()) {
            Some(worktree) => worktree.changes()?,
            None => Default::default(),
        };
        if let Some(ids) = &ids {
            if let Some(old) = &prior {
                let chats = &old.snapshot.verified.chats;
                changes.extend(ids.iter().filter(|id| !chats.contains_key(*id)).cloned());
                changes.extend(
                    chats
                        .keys()
                        .filter(|id| ids.binary_search(id).is_err())
                        .cloned(),
                );
            } else {
                changes.extend(ids.iter().cloned());
            }
        }
        if let Some(old) = &prior
            && output == Output::Git
            && old.snapshot.git
            && old.limit == limit
            && changes.is_empty()
            && old
                .images
                .iter()
                .all(|(id, stamps)| image_input(storage, id).is_ok_and(|new| &new == stamps))
        {
            let current = old.snapshot.clone();
            *slot = prior;
            return Ok(current);
        }

        let (repo, objects, backing, mut allocated) = match &prior {
            Some(index) => (
                index.snapshot.open()?,
                index.snapshot.objects.clone(),
                index.snapshot.backing.clone(),
                index.allocated,
            ),
            None => {
                use std::os::unix::fs::PermissionsExt;
                let parent = std::env::temp_dir().canonicalize()?;
                if !crate::durable_storage::git_staging_is_independent(&parent)? {
                    return Err(invalid());
                }
                let directory = tempfile::Builder::new()
                    .permissions(std::fs::Permissions::from_mode(0o700))
                    .tempdir_in(parent)?;
                let repo = Repository::init_opts(
                    directory.path(),
                    git2::RepositoryInitOptions::new()
                        .bare(true)
                        .external_template(false),
                )
                .map_err(io::Error::other)?;
                // The workspace ODB is a read-through source, not a proof of
                // portability. Recompute the IDs from the current input and
                // verify the selected records even on the first hit after restart.
                let backing = if output == Output::Git
                    && let Ok(reader) = GitHistoryReader::open(&storage.location)
                    && storage.location.to_str().is_some()
                {
                    reader
                        .attach_chat_objects(&storage.dir, &repo)
                        .map_err(io::Error::other)?;
                    Some(Arc::new((reader, storage.dir.try_clone()?)))
                } else {
                    None
                };
                (repo, Arc::new(directory), backing, 0)
            }
        };

        let mut store = Store::resume(&repo, prior.as_ref())?;
        store.initialize(root.is_some())?;
        let mut budget = usize::try_from(limit).unwrap_or(usize::MAX);
        let mut images = BTreeMap::new();
        let mut references = Attachments::new();
        let mut verified = VerifiedChats::default();
        let mut worktree = prior.as_mut().and_then(|old| old.worktree.take());
        if let Some(root) = root.as_ref() {
            if worktree.is_none() {
                worktree = Some(worktree::Worktree::open(storage, root, objects.path())?);
            }
            let current = worktree.as_ref().ok_or_else(invalid)?;
            let mut index = current.take_index()?;
            if let Some(old) = &prior {
                verified.chats = old.snapshot.verified.chats.clone();
            }
            for physical in &changes {
                let id = identities.wire(physical);
                if ids
                    .as_ref()
                    .is_some_and(|ids| ids.binary_search(physical).is_err())
                {
                    if verified.chats.remove(id).is_some() {
                        index
                            .remove_dir(std::path::Path::new(physical), 0)
                            .map_err(io::Error::other)?;
                        store.chats.remove(id).map_err(io::Error::other)?;
                    }
                    continue;
                }
                worktree::stage(&mut index, root, physical, &mut budget, |chat, hash| {
                    if identities.is_mapped() {
                        identities::reidentify(&mut chat.metadata, |id| {
                            identities.wire(id).to_owned()
                        })?;
                    }
                    allocated = allocated.saturating_add(chat.length + chat.metadata.len() as u64);

                    store.chat(id, &chat.metadata, chat.archive, |pages| {
                        let mut lines = Lines::new(&mut chat.history, chat.length);
                        while let Some(line) = lines.next()? {
                            hash.update(line);
                            pages.write_all(line)?;
                        }
                        Ok(())
                    })
                })?;
                let oid = store
                    .chats
                    .get(id)
                    .map_err(io::Error::other)?
                    .ok_or_else(invalid)?
                    .id();
                let checked = read_record(
                    &repo,
                    id,
                    oid,
                    &mut BoundedWriter {
                        out: io::sink(),
                        remaining: limit,
                    },
                    Projection::VerifyPortable,
                    None,
                )?;
                verified.chats.insert(id.to_owned(), checked);
            }
            for chat in verified.chats.values() {
                merge_references(&mut references, &chat.references)?;
            }
            current.set_index(&mut index)?;
            if !current.matches(root)?
                || situate_host::fs::file_change_identity(&root.dir_metadata()?) != directory
            {
                return Err(io::ErrorKind::WouldBlock.into());
            }
        }
        for (id, usage) in references {
            let input = image_input(storage, &id)?;
            let image = if let Some(known) = prior
                .as_ref()
                .filter(|old| old.images.get(&id) == Some(&input))
                .and_then(|old| old.snapshot.verified.images.get(&id))
            {
                if !usage.matches(&known.reference) {
                    return Err(invalid());
                }
                for file in &input {
                    budget = budget
                        .checked_sub(file.length as usize)
                        .ok_or_else(too_large)?;
                }
                known.clone()
            } else {
                let record = read_attachment(storage, id.clone(), &usage, &mut budget)?;
                if image_input(storage, &id)? != input {
                    return Err(io::ErrorKind::WouldBlock.into());
                }
                allocated = allocated.saturating_add(record.bytes.len() as u64);
                let reference = record.reference()?;
                store.attachment(&record, &reference)?;
                let oid = store
                    .attachments
                    .get(&id)
                    .map_err(io::Error::other)?
                    .ok_or_else(invalid)?
                    .id();
                let mut meter = Meter::new(io::sink());
                write_attachment(&mut meter, &record)?;
                Arc::new(VerifiedImage {
                    oid,
                    reference,
                    summary: Summary::finish(meter),
                })
            };
            images.insert(id.clone(), input);
            verified.images.insert(id, image);
        }
        if let Some(old) = &prior {
            for id in old.images.keys().filter(|key| !images.contains_key(*key)) {
                store.attachments.remove(id).map_err(io::Error::other)?;
            }
        }
        let tree = store.finish()?;
        let git = output == Output::Git;
        let (length, digest) = if git {
            verified.fingerprint(tree, limit)?
        } else if output == Output::Digest
            && let Some(old) = &prior
            && !old.snapshot.git
            && old.snapshot.tree == tree
            && old.snapshot.length <= limit
        {
            verified = (*old.snapshot.verified).clone();
            (old.snapshot.length, old.snapshot.digest)
        } else {
            let mut meter = Meter::new(out);
            read_tree(
                &repo,
                tree,
                &mut meter,
                limit,
                Projection::VerifyPortable,
                &mut verified,
            )?;
            meter.finish()
        };
        let snapshot = ChatSnapshot {
            objects,
            backing,
            tree,
            verified: Arc::new(verified),
            length,
            digest,
            git,
        };
        if !identities.is_mapped() {
            *slot = Some(Index {
                snapshot: snapshot.clone(),
                worktree,
                images,
                directory,
                limit,
                allocated,
            });
        }
        Ok(snapshot)
    }
}

impl ChatSnapshot {
    pub fn digest(&self) -> [u8; 32] {
        self.digest
    }
    pub fn git_fingerprint(&self) -> io::Result<[u8; 32]> {
        Ok(self.verified.fingerprint(self.tree, self.length)?.1)
    }

    pub fn stream_digest(&self) -> io::Result<[u8; 32]> {
        let mut meter = Meter::new(io::sink());
        self.write_stream(&mut meter)?;
        Ok(meter.finish().1)
    }

    pub fn write_stream(&self, out: impl Write) -> io::Result<()> {
        read_tree(
            &self.open()?,
            self.tree,
            out,
            self.length,
            Projection::VerifyPortable,
            &mut (*self.verified).clone(),
        )
    }

    #[cfg(test)]
    pub(crate) fn shares_chat(&self, other: &Self, id: &str) -> bool {
        Arc::ptr_eq(&self.verified.chats[id], &other.verified.chats[id])
    }

    pub(crate) fn open(&self) -> io::Result<Repository> {
        let repo = Repository::open_bare(self.objects.path()).map_err(io::Error::other)?;
        if let Some(backing) = &self.backing {
            backing
                .0
                .attach_chat_objects(&backing.1, &repo)
                .map_err(io::Error::other)?;
        }
        Ok(repo)
    }

    /// Copy the selected closure, not every object ever projected in this session.
    pub(crate) fn install(&self, target: &Repository) -> crate::content::Result<Oid> {
        self.install_after(target, None)
    }

    pub(crate) fn install_after(
        &self,
        target: &Repository,
        prior: Option<&git2::Odb<'_>>,
    ) -> crate::content::Result<Oid> {
        let source = self.open()?;
        let input = source.odb()?;
        let output = target.odb()?;
        let mut pending = vec![(self.tree, ObjectType::Tree)];
        while let Some((id, kind)) = pending.pop() {
            // Only a fully authenticated range proves the transitive closure.
            if prior.is_some_and(|db| db.exists(id)) {
                continue;
            }
            // A previous checkpoint may have stopped between writing a tree
            // and its children. Only a blob has no dependencies to visit.
            if kind == ObjectType::Blob && output.exists(id) {
                continue;
            }
            let object = input.read(id)?;
            if object.kind() != kind || Oid::hash_object(kind, object.data())? != id {
                return Err(invalid().into());
            }
            match object.kind() {
                ObjectType::Tree => {
                    for entry in source.find_tree(id)?.iter() {
                        pending.push((entry.id(), entry.kind().ok_or_else(invalid)?));
                    }
                }
                ObjectType::Blob => (),
                _ => return Err(invalid().into()),
            }
            if output.exists(id) {
                let present = output.read(id)?;
                if present.kind() != kind || present.data() != object.data() {
                    return Err(invalid().into());
                }
            } else if output.write(kind, object.data())? != id {
                return Err(invalid().into());
            }
        }
        Ok(self.tree)
    }
}
