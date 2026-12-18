use super::*;
use crate::{content::GitHistoryReader, conversation_history::portable::identities};
use std::{fs::File, os::unix::fs::FileExt, sync::Mutex};

// The V2 digest covers the complete ordered stream. Keep the canonical bytes
// of checked Git subtrees in one anonymous file so hashing a new view needs
// neither a second JSON pass nor inflation of every unchanged Git blob.
pub(super) struct Record {
    file: Arc<File>,
    offset: u64,
    length: u64,
    digest: [u8; 32],
}

impl Record {
    pub(super) fn copy(&self, out: impl Write) -> io::Result<()> {
        let mut meter = Meter::new(out);
        let mut buffer = [0; 32 * 1024];
        while meter.length < self.length {
            let count = (self.length - meter.length).min(buffer.len() as u64) as usize;
            self.file
                .read_exact_at(&mut buffer[..count], self.offset + meter.length)?;
            meter.write_all(&buffer[..count])?;
        }
        if meter.finish().1 != self.digest {
            return Err(invalid());
        }
        Ok(())
    }
}

/// An open workspace shares only strict portable projections. Neither the
/// scratch ODB nor its input stamps confer authority to update a workspace.
#[derive(Clone, Default)]
pub struct ChatTrees(Arc<Mutex<Option<Index>>>);

struct Index {
    snapshot: ChatSnapshot,
    inputs: BTreeMap<String, Input>,
    images: BTreeMap<String, [Stamp; 2]>,
    mapped: bool,
    initialized: bool,
    limit: u64,
    allocated: u64,
    records: Arc<File>,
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

#[derive(PartialEq, Eq)]
struct Input {
    metadata: Stamp,
    history: Stamp,
    archive: Option<Stamp>,
}

impl Input {
    fn read(root: &Dir, name: &str) -> io::Result<Self> {
        use cap_fs_ext::DirExt;
        let dir = root.open_dir_nofollow(name)?;
        let archive = match Stamp::read(&dir, super::super::super::ARCHIVE) {
            Ok(stamp) => Some(stamp),
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(error),
        };
        Ok(Self {
            metadata: Stamp::read(&dir, "metadata.json")?,
            history: Stamp::read(&dir, "history.jsonl")?,
            archive,
        })
    }

    fn status(root: &Dir, ids: &[String]) -> io::Result<Vec<Self>> {
        let read = |chunk: &[String]| {
            chunk
                .iter()
                .map(|id| Self::read(root, id))
                .collect::<io::Result<Vec<_>>>()
        };
        if ids.len() < 1024 {
            return read(ids);
        }
        // Keep the Git order while bounding concurrent metadata I/O.
        std::thread::scope(|scope| {
            let workers = ids
                .chunks(ids.len().div_ceil(4))
                .map(|chunk| scope.spawn(move || read(chunk)))
                .collect::<Vec<_>>();
            let mut status = Vec::with_capacity(ids.len());
            for worker in workers {
                status.extend(worker.join().map_err(|_| invalid())??);
            }
            Ok(status)
        })
    }

    fn length(&self) -> u64 {
        self.metadata.length
            + self.history.length
            + self.archive.as_ref().map_or(0, |file| file.length)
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
            chats: directory("chats", old.inputs.len())?,
            attachments: directory("attachments", old.images.len())?,
        })
    }
}

impl ChatTrees {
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
        let ids = view_ids(root.as_ref())?;
        let status = match root.as_ref().zip(ids.as_ref()) {
            Some((dir, ids)) => {
                let identities = identities::Identities::read(dir, ids)?;
                let status = Input::status(dir, ids)?;
                if output == Output::Git
                    && !identities.is_mapped()
                    && let Some(old) = slot.as_ref()
                    && old.initialized
                    && !old.mapped
                    && old.snapshot.git
                    && old.limit == limit
                    && old.inputs.iter().eq(ids.iter().zip(&status))
                    && old.images.iter().all(|(id, stamps)| {
                        image_input(storage, id).is_ok_and(|new| &new == stamps)
                    })
                {
                    return Ok(old.snapshot.clone());
                }
                Some((identities, status))
            }
            None => None,
        };
        // Bound unreachable objects from edits. A live upload may still own
        // the old ODB, so rotate rather than pruning it in place.
        let prior = slot.take().filter(|index| index.allocated < limit);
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
        let records = match &prior {
            Some(index) => index.records.clone(),
            None => Arc::new(tempfile::tempfile_in(objects.path())?),
        };
        let mut store = Store::resume(&repo, prior.as_ref())?;
        store.initialize(ids.is_some())?;
        let mut budget = usize::try_from(limit).unwrap_or(usize::MAX);
        let mut inputs = BTreeMap::new();
        let mut images = BTreeMap::new();
        let mut mapped = false;
        let mut references = Attachments::new();
        let mut verified = VerifiedChats::default();
        if let (Some(root), Some(ids), Some((identities, status))) =
            (root.as_ref(), ids.as_ref(), status)
        {
            mapped = identities.is_mapped();
            for (physical, input) in ids.iter().zip(status) {
                let id = identities.wire(physical);
                if let Some(known) = prior
                    .as_ref()
                    .filter(|old| !mapped && !old.mapped && old.inputs.get(id) == Some(&input))
                    .and_then(|old| old.snapshot.verified.chats.get(id))
                {
                    merge_references(&mut references, &known.references)?;
                    budget = budget
                        .checked_sub(input.length() as usize)
                        .ok_or_else(too_large)?;
                    verified.chats.insert(id.to_owned(), known.clone());
                } else {
                    let mut chat = Chat::read(root, physical, &mut budget)?;
                    if mapped {
                        identities::reidentify(&mut chat.metadata, |id| {
                            identities.wire(id).to_owned()
                        })?;
                    }
                    allocated = allocated.saturating_add(chat.length + chat.metadata.len() as u64);

                    store.chat(id, &chat.metadata, chat.archive, |pages| {
                        let mut output = BoundedWriter {
                            out: pages,
                            remaining: limit,
                        };
                        validate_history(
                            id,
                            &chat.metadata,
                            Lines::new(&mut chat.history, chat.length),
                            &mut references,
                            Projection::Portable,
                            &mut output,
                        )?;
                        Ok(())
                    })?;
                    let oid = store
                        .chats
                        .get(id)
                        .map_err(io::Error::other)?
                        .ok_or_else(invalid)?
                        .id();
                    let mut file = records.as_ref();
                    let offset = file.stream_position()?;
                    let mut record = BoundedWriter {
                        out: Meter::new(file),
                        remaining: limit,
                    };
                    let mut checked = read_record(
                        &repo,
                        id,
                        oid,
                        &mut record,
                        Projection::VerifyPortable,
                        None,
                    )?;
                    let (length, digest) = record.out.finish();
                    Arc::get_mut(&mut checked).expect("fresh record").record = Some(Record {
                        file: records.clone(),
                        offset,
                        length,
                        digest,
                    });
                    verified.chats.insert(id.to_owned(), checked);
                    if Input::read(root, physical)? != input {
                        return Err(io::ErrorKind::WouldBlock.into());
                    }
                }
                if inputs.insert(id.to_owned(), input).is_some() {
                    return Err(invalid());
                }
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
            for id in old.inputs.keys().filter(|key| !inputs.contains_key(*key)) {
                store.chats.remove(id).map_err(io::Error::other)?;
            }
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
        *slot = Some(Index {
            snapshot: snapshot.clone(),
            inputs,
            images,
            mapped,
            initialized: ids.is_some(),
            limit,
            allocated,
            records,
        });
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

    #[cfg(test)]
    pub(crate) fn corrupt_record(&self, id: &str) {
        let record = self.verified.chats[id].record.as_ref().unwrap();
        record.file.write_all_at(b"!", record.offset).unwrap();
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
