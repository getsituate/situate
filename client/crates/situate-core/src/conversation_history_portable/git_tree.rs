use super::*;
use crate::content::git_storage;
use git2::{ObjectType, Oid, Repository, TreeBuilder};
use std::{collections::BTreeMap, sync::Arc};

#[cfg(any(target_vendor = "apple", windows))]
#[path = "chat_trees.rs"]
pub(crate) mod incremental;

const FILE: i32 = 0o100644;
const DIR: i32 = 0o040000;
// Seal at the first line ending at or beyond this size. Appending a turn only
// rewrites the open tail, and packed blobs never require a full transcript read.
const PAGE: usize = 1024 * 1024;
const MAX_PAGE: usize = PAGE - 1 + MAX_ENTRY_BYTES as usize;
const MAX_PAGES: usize = (u32::MAX as usize).div_ceil(PAGE);

/// Writes a V2 capture to a private Git object database, without updating refs.
/// Discard the staging repository on failure: it may contain unreachable objects.
pub fn write_git_tree(repo: &Repository, source: impl Read, byte_limit: u64) -> io::Result<Oid> {
    let mut store = Store::new(repo)?;
    decode_stream(source, byte_limit, &mut store, Projection::VerifyPortable)?;
    store.finish()
}

pub(crate) fn write_checkpoint(repo: &Repository, storage: &Storage) -> io::Result<Oid> {
    let root = portable_root(storage)?;
    let ids = view_ids(root.as_ref())?;
    let mut store = Store::new(repo)?;
    store.initialize(ids.is_some())?;
    let mut attachments = Attachments::new();
    if let Some((root, ids)) = root.as_ref().zip(ids.as_ref()) {
        let identities = super::super::identities::Identities::read(root, ids)?;
        for physical in ids {
            let id = identities.wire(physical);
            let mut remaining = usize::MAX;
            let mut chat = Chat::read(root, physical, &mut remaining)?;
            if identities.is_mapped() {
                super::super::identities::reidentify(&mut chat.metadata, |id| {
                    identities.wire(id).to_owned()
                })?;
            }
            store.chat(id, &chat.metadata, chat.archive, |pages| {
                validate_history(
                    id,
                    &chat.metadata,
                    Lines::new(&mut chat.history, chat.length),
                    &mut attachments,
                    Projection::VerifyCheckpoint,
                    pages,
                )
            })?;
        }
    }
    for (id, usage) in attachments {
        let mut remaining = usize::MAX;
        let image = read_attachment(storage, id, &usage, &mut remaining)?;
        store.attachment(&image, &image.reference()?)?;
    }
    store.finish()
}

impl<'a> Store<'a> {
    fn new(repo: &'a Repository) -> io::Result<Self> {
        Ok(Self {
            repo,
            root: builder(repo)?,
            chats: builder(repo)?,
            attachments: builder(repo)?,
        })
    }

    fn finish(mut self) -> io::Result<Oid> {
        if !self.chats.is_empty() {
            subtree(self.repo, &mut self.root, "chats", &mut self.chats)?;
        }
        if !self.attachments.is_empty() {
            subtree(
                self.repo,
                &mut self.root,
                "attachments",
                &mut self.attachments,
            )?;
        }
        git_storage::write_tree(self.repo, &mut self.root).map_err(io::Error::other)
    }
}

fn builder(repo: &Repository) -> io::Result<TreeBuilder<'_>> {
    repo.treebuilder(None).map_err(io::Error::other)
}

fn subtree(
    repo: &Repository,
    parent: &mut TreeBuilder<'_>,
    name: &str,
    child: &mut TreeBuilder<'_>,
) -> io::Result<()> {
    let id = git_storage::write_tree(repo, child).map_err(io::Error::other)?;
    parent.insert(name, id, DIR).map_err(io::Error::other)?;
    Ok(())
}

fn blob(repo: &Repository, tree: &mut TreeBuilder<'_>, name: &str, data: &[u8]) -> io::Result<()> {
    let id = git_storage::write_object(repo, ObjectType::Blob, data).map_err(io::Error::other)?;
    tree.insert(name, id, FILE).map_err(io::Error::other)?;
    Ok(())
}

fn boolean(value: bool) -> &'static [u8] {
    if value { b"true" } else { b"false" }
}

struct Store<'a> {
    repo: &'a Repository,
    root: TreeBuilder<'a>,
    chats: TreeBuilder<'a>,
    attachments: TreeBuilder<'a>,
}

impl Destination for Store<'_> {
    fn initialize(&mut self, initialized: bool) -> io::Result<()> {
        blob(
            self.repo,
            &mut self.root,
            "initialized.json",
            boolean(initialized),
        )
    }

    fn chat(
        &mut self,
        id: &str,
        metadata: &str,
        archive: Option<bool>,
        history: impl FnOnce(&mut dyn Write) -> io::Result<()>,
    ) -> io::Result<()> {
        let mut pages = Pages {
            repo: self.repo,
            tree: builder(self.repo)?,
            tail: Vec::new(),
        };
        history(&mut pages)?;
        if pages.tree.is_empty() || !pages.tail.is_empty() {
            pages.seal()?;
        }
        let mut chat = builder(self.repo)?;
        subtree(self.repo, &mut chat, "history", &mut pages.tree)?;
        blob(self.repo, &mut chat, "metadata.json", metadata.as_bytes())?;
        if let Some(value) = archive {
            blob(self.repo, &mut chat, "archive.json", boolean(value))?;
        }
        subtree(self.repo, &mut self.chats, id, &mut chat)
    }

    fn attachment(
        &mut self,
        record: &Attachment,
        _: &super::super::AttachmentRef,
    ) -> io::Result<()> {
        let mut files = builder(self.repo)?;
        blob(
            self.repo,
            &mut files,
            "metadata.json",
            record.metadata.as_bytes(),
        )?;
        blob(self.repo, &mut files, "content.bin", &record.bytes)?;
        subtree(self.repo, &mut self.attachments, &record.id, &mut files)
    }
}

struct Pages<'a> {
    repo: &'a Repository,
    tree: TreeBuilder<'a>,
    tail: Vec<u8>,
}

impl Pages<'_> {
    fn seal(&mut self) -> io::Result<()> {
        let name = format!("{:04}.jsonl", self.tree.len());
        blob(self.repo, &mut self.tree, &name, &self.tail)?;
        self.tail.clear();
        Ok(())
    }
}

impl Write for Pages<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        for part in bytes.split_inclusive(|&byte| byte == b'\n') {
            self.tail.extend_from_slice(part);
            if self.tail.len() >= PAGE && self.tail.last() == Some(&b'\n') {
                self.seal()?;
            }
        }
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Emits the exact V2 stream into private staging. Discard partial output on error.
pub fn read_git_tree(
    repo: &Repository,
    tree: Oid,
    out: impl Write,
    byte_limit: u64,
) -> io::Result<()> {
    read_tree(
        repo,
        tree,
        out,
        byte_limit,
        Projection::VerifyPortable,
        &mut VerifiedChats::default(),
    )
}

/// Ancestors are never materialized as live chats. Accept only the same
/// payload-free migration markers that the local checkpoint writer emits.
#[cfg(test)]
pub(crate) fn validate_ancestor(repo: &Repository, tree: Oid, byte_limit: u64) -> io::Result<()> {
    read_tree(
        repo,
        tree,
        io::sink(),
        byte_limit,
        Projection::VerifyCheckpoint,
        &mut VerifiedChats::default(),
    )
}

#[derive(Default, Clone)]
pub(crate) struct VerifiedChats {
    chats: BTreeMap<String, Arc<VerifiedChat>>,
    images: BTreeMap<String, Arc<VerifiedImage>>,
}

struct VerifiedImage {
    oid: Oid,
    reference: super::super::AttachmentRef,
    summary: Summary,
}

#[derive(Clone, Copy)]
struct Summary {
    length: u64,
    hash: [u8; 32],
}

impl Summary {
    fn finish(meter: Meter<impl Write>) -> Self {
        let (length, hash) = meter.finish();
        Self { length, hash }
    }
}

impl VerifiedChats {
    // Each digest covers one complete, typed and length-framed V2 record,
    // including its ID. Bind their order and the initialized/empty distinction
    // without reading any unchanged history pages or images.
    pub(crate) fn fingerprint(&self, tree: Oid, limit: u64) -> io::Result<(u64, [u8; 32])> {
        let mut length = MAGIC.len() as u64 + 2;
        let mut hash = ring::digest::Context::new(&ring::digest::SHA256);
        hash.update(b"situate-chat-tree-v1");
        hash.update(tree.as_bytes());
        for record in self
            .chats
            .values()
            .map(|chat| chat.summary)
            .chain(self.images.values().map(|image| image.summary))
        {
            length = length.checked_add(record.length).ok_or_else(too_large)?;
            hash.update(&record.hash);
        }
        if length > limit {
            return Err(too_large());
        }
        Ok((length, hash.finish().as_ref().try_into().expect("SHA-256")))
    }
}

struct VerifiedChat {
    oid: Oid,
    summary: Summary,
    references: Attachments,
}

fn read_record(
    repo: &Repository,
    id: &str,
    oid: Oid,
    out: &mut BoundedWriter<impl Write>,
    verify: Projection,
    known: Option<&Arc<VerifiedChat>>,
) -> io::Result<Arc<VerifiedChat>> {
    let (metadata, archive, mut history) = open_chat(repo, oid)?;
    let length = u64::from(history.length);
    let remaining = out.remaining;
    let mut meter = Meter::new(out);
    write_chat_header(&mut meter, id, &metadata, archive, length)?;
    if length.saturating_add(meter.length) >= remaining {
        return Err(too_large());
    }
    if let Some(chat) = known {
        if io::copy(&mut history, &mut meter)? != length
            || Summary::finish(meter).hash != chat.summary.hash
        {
            return Err(invalid());
        }
        return Ok(chat.clone());
    }
    let mut references = Attachments::new();
    validate_history(
        id,
        &metadata,
        Lines::new(history, length),
        &mut references,
        verify,
        &mut meter,
    )?;
    Ok(Arc::new(VerifiedChat {
        oid,
        summary: Summary::finish(meter),
        references,
    }))
}

fn merge_references(all: &mut Attachments, references: &Attachments) -> io::Result<()> {
    for (id, usage) in references {
        super::super::require_attachment(all, id, &usage.mime, usage.metadata.as_ref())?;
    }
    Ok(())
}

pub(crate) fn read_tree(
    repo: &Repository,
    tree: Oid,
    out: impl Write,
    byte_limit: u64,
    verify: Projection,
    verified: &mut VerifiedChats,
) -> io::Result<()> {
    visit_tree(repo, tree, out, byte_limit, verify, verified, false)
}

pub(crate) fn check_tree(
    repo: &Repository,
    tree: Oid,
    byte_limit: u64,
    verify: Projection,
    verified: &mut VerifiedChats,
) -> io::Result<()> {
    visit_tree(repo, tree, io::sink(), byte_limit, verify, verified, true)
}

fn visit_tree(
    repo: &Repository,
    tree: Oid,
    out: impl Write,
    byte_limit: u64,
    verify: Projection,
    verified: &mut VerifiedChats,
    checking: bool,
) -> io::Result<()> {
    let mut out = BoundedWriter {
        out,
        remaining: byte_limit,
    };
    let mut root = entries(repo, tree, 3)?;
    let initialized = read_bool(repo, take(&mut root, "initialized.json", FILE)?)?;
    out.write_all(MAGIC)?;
    out.write_all(&[u8::from(initialized)])?;
    let mut attachments = Attachments::new();
    let mut next = VerifiedChats::default();
    if initialized && root.contains_key("chats") {
        let chats = entries(repo, take(&mut root, "chats", DIR)?, MAX_CONVERSATIONS)?;
        for (id, (mode, oid)) in chats {
            validate_portable_id(&id)?;
            if mode != DIR {
                return Err(invalid());
            }
            let known = verified.chats.get(&id).filter(|chat| chat.oid == oid);
            let chat = match (checking, known) {
                (true, Some(chat)) => {
                    out.remaining = out
                        .remaining
                        .checked_sub(chat.summary.length)
                        .ok_or_else(too_large)?;
                    chat.clone()
                }
                _ => read_record(repo, &id, oid, &mut out, verify, known)?,
            };
            merge_references(&mut attachments, &chat.references)?;
            next.chats.insert(id, chat);
        }
    }
    if !attachments.is_empty() {
        let mut records = entries(
            repo,
            take(&mut root, "attachments", DIR)?,
            attachments.len(),
        )?;
        for (id, expected) in attachments {
            let oid = take(&mut records, &id, DIR)?;
            let image = if checking
                && let Some(image) = verified.images.get(&id).filter(|image| image.oid == oid)
            {
                out.remaining = out
                    .remaining
                    .checked_sub(image.summary.length)
                    .ok_or_else(too_large)?;
                image.clone()
            } else {
                let record = open_attachment(repo, id.clone(), oid)?;
                let reference = record.reference()?;
                let mut meter = Meter::new(&mut out);
                write_attachment(&mut meter, &record)?;
                Arc::new(VerifiedImage {
                    oid,
                    reference,
                    summary: Summary::finish(meter),
                })
            };
            if !expected.matches(&image.reference) {
                return Err(invalid());
            }
            next.images.insert(id, image);
        }
    }
    if !root.is_empty() {
        return Err(invalid());
    }
    out.write_all(b"E")?;
    *verified = next;
    Ok(())
}

fn open_chat(repo: &Repository, oid: Oid) -> io::Result<(String, Option<bool>, History<'_>)> {
    let mut chat = entries(repo, oid, 3)?;
    let archive = if chat.contains_key("archive.json") {
        Some(read_bool(repo, take(&mut chat, "archive.json", FILE)?)?)
    } else {
        None
    };
    let metadata = text(read_blob(
        repo,
        take(&mut chat, "metadata.json", FILE)?,
        MAX_METADATA,
    )?)?;
    let history = History::open(repo, take(&mut chat, "history", DIR)?)?;
    if !chat.is_empty() {
        return Err(invalid());
    }
    Ok((metadata, archive, history))
}

#[cfg(any(target_vendor = "apple", windows))]
pub(crate) fn copy_digest(repo: &Repository, id: &str, oid: Oid) -> io::Result<[u8; 32]> {
    let (metadata, archive, mut history) = open_chat(repo, oid)?;
    let mut meter = Meter::new(io::sink());
    let length = u64::from(history.length);
    write_chat_header(&mut meter, id, &metadata, archive, length)?;
    if io::copy(&mut history, &mut meter)? != length {
        return Err(invalid());
    }
    Ok(meter.finish().1)
}

#[cfg(any(target_vendor = "apple", windows))]
fn suffix<'a>(
    repo: &'a Repository,
    base: Oid,
    next: Oid,
) -> io::Result<Option<Lines<History<'a>>>> {
    let (_, _, mut prefix) = open_chat(repo, base)?;
    let (_, _, mut history) = open_chat(repo, next)?;
    let length = u64::from(prefix.length);
    if history.length <= prefix.length
        || !super::super::addition::same_prefix(&mut prefix, &mut history, length)?
    {
        return Ok(None);
    }
    let remaining = u64::from(history.length) - length;
    Ok(Some(Lines::new(history, remaining)))
}

#[cfg(any(target_vendor = "apple", windows))]
pub(crate) fn only_renames_since(repo: &Repository, base: Oid, next: Oid) -> io::Result<bool> {
    let Some(mut lines) = suffix(repo, base, next)? else {
        return Ok(false);
    };
    while let Some(line) = lines.next()? {
        let entry = serde_json::from_slice(line).map_err(|_| invalid())?;
        if !super::super::addition::rename_action(&entry) {
            return Ok(false);
        }
    }
    Ok(true)
}

// Keep the continued path selected. The rename receipts keep their original
// IDs and parents on the sibling path, independent of which peer receives first.
#[cfg(any(target_vendor = "apple", windows))]
pub(crate) fn join_rename(
    repo: &Repository,
    base: Oid,
    renamed: Oid,
    continued: Oid,
) -> io::Result<Option<Oid>> {
    use crate::conversation_history::{ConversationMetadata, HistoryEntry};
    let Some(mut actions) = suffix(repo, base, renamed)? else {
        return Ok(None);
    };
    let Some(mut incoming) = suffix(repo, base, continued)? else {
        return Ok(None);
    };
    let metadata = |tree| -> io::Result<ConversationMetadata> {
        serde_json::from_str(&open_chat(repo, tree)?.0).map_err(|_| invalid())
    };
    let mut previous = metadata(base)?;
    let expected = metadata(renamed)?;
    let detached = previous.selected_entry_id == expected.selected_entry_id;
    let mut pages = Pages {
        repo,
        tree: builder(repo)?,
        tail: Vec::new(),
    };
    let mut history = open_chat(repo, continued)?.2;
    io::copy(&mut history, &mut pages)?;
    let mut included = None;
    while let Some(line) = actions.next()? {
        let entry: HistoryEntry = serde_json::from_slice(line).map_err(|_| invalid())?;
        let action = &entry.data["action"];
        if !super::super::addition::rename_action(&entry)
            || ((!detached || included.is_some()) && entry.parent_id != previous.selected_entry_id)
            || action["expected"] != previous.title
        {
            return Ok(None);
        }
        previous.title = action["title"]
            .as_str()
            .ok_or_else(invalid)?
            .trim()
            .to_owned();
        previous.selected_entry_id = Some(entry.id.clone());
        let mut found = false;
        while let Some(other) = incoming.next()? {
            let item: HistoryEntry = serde_json::from_slice(other).map_err(|_| invalid())?;
            if item.id == entry.id {
                if line != other {
                    return Ok(None);
                }
                found = true;
                break;
            }
        }
        if included.replace(found).is_some_and(|prior| prior != found) {
            return Ok(None);
        }
        if !found {
            pages.write_all(line)?;
        }
    }
    if (!detached && previous.selected_entry_id != expected.selected_entry_id)
        || previous.title != expected.title
    {
        return Ok(None);
    }
    if included == Some(true) {
        return Ok(Some(continued));
    }
    if !pages.tail.is_empty() {
        pages.seal()?;
    }
    let chat = repo.find_tree(continued).map_err(io::Error::other)?;
    let mut result = repo.treebuilder(Some(&chat)).map_err(io::Error::other)?;
    subtree(repo, &mut result, "history", &mut pages.tree)?;
    Ok(Some(result.write().map_err(io::Error::other)?))
}

#[cfg(any(target_vendor = "apple", windows))]
pub(crate) fn empty_history(repo: &Repository, chat: Oid) -> io::Result<bool> {
    Ok(open_chat(repo, chat)?.2.length == 0)
}

#[cfg(any(target_vendor = "apple", windows))]
pub(crate) fn retains_copy(repo: &Repository, original: Oid, installed: Oid) -> io::Result<bool> {
    if original == installed {
        return Ok(true);
    }
    use crate::conversation_history::ConversationMetadata;
    let (old, _, prefix) = open_chat(repo, original)?;
    let (new, _, history) = open_chat(repo, installed)?;
    let before: ConversationMetadata = serde_json::from_str(&old).map_err(|_| invalid())?;
    let after: ConversationMetadata = serde_json::from_str(&new).map_err(|_| invalid())?;
    if before.id != after.id
        || before.revision > after.revision
        || (before.revision == after.revision && old != new)
        || prefix.length > history.length
    {
        return Ok(false);
    }
    let length = u64::from(prefix.length);
    use super::super::addition;
    let next_length = u64::from(history.length);
    if addition::same_prefix(prefix, history, length)? {
        return Ok(true);
    }
    if length == next_length {
        return Ok(false);
    }
    let Some((common, start)) = addition::displaced_renames(
        Lines::new(open_chat(repo, original)?.2, length),
        Lines::new(open_chat(repo, installed)?.2, next_length),
        &before,
    )?
    else {
        return Ok(false);
    };
    let mut next = open_chat(repo, installed)?.2;
    io::copy(&mut next.by_ref().take(common), &mut io::sink())?;
    addition::extends_selected_tip(Lines::new(next, next_length - common), &start, &after, true)
}

fn open_attachment(repo: &Repository, id: String, oid: Oid) -> io::Result<Attachment> {
    let mut files = entries(repo, oid, 2)?;
    Ok(Attachment {
        id,
        metadata: text(read_blob(
            repo,
            take(&mut files, "metadata.json", FILE)?,
            MAX_ATTACHMENT_METADATA,
        )?)?,
        bytes: read_blob(
            repo,
            take(&mut files, "content.bin", FILE)?,
            attachment::MAX_ATTACHMENT_BYTES,
        )?,
    })
}

#[cfg(any(target_vendor = "apple", windows))]
impl VerifiedChats {
    pub(crate) fn attachments_for(&self, id: &str) -> impl Iterator<Item = (&str, Oid)> {
        self.chats
            .get(id)
            .into_iter()
            .flat_map(|chat| chat.references.keys())
            .map(|name| (name.as_str(), self.images[name].oid))
    }

    pub(crate) fn exclusive_attachments(&self, id: &str) -> impl Iterator<Item = &str> {
        self.attachments_for(id)
            .map(|(name, _)| name)
            .filter(move |name| {
                !self
                    .chats
                    .iter()
                    .any(|(other, chat)| other != id && chat.references.contains_key(*name))
            })
    }

    pub(crate) fn chat_digest(&self, id: &str) -> Option<[u8; 32]> {
        self.chats.get(id).map(|chat| chat.summary.hash)
    }

    pub(crate) fn contains(&self, id: &str) -> bool {
        self.chats.contains_key(id)
    }

    pub(crate) fn checkout(
        &self,
        repo: &Repository,
        tree: Oid,
        id: &str,
        storage: &Storage,
        limit: u64,
    ) -> io::Result<Option<Vec<String>>> {
        let Some(chat) = self.chats.get(id) else {
            return Ok(None);
        };
        let references = &chat.references;
        let (metadata, archive, mut history) = open_chat(repo, chat.oid)?;
        let mut stage = Stage(storage);
        stage.initialize(true)?;
        let length = u64::from(history.length);
        if length > limit {
            return Err(too_large());
        }
        stage.chat(id, &metadata, archive, |out| {
            if io::copy(&mut history, out)? != length {
                return Err(invalid());
            }
            Ok(())
        })?;
        if !references.is_empty() {
            let mut root = entries(repo, tree, 3)?;
            let mut records = entries(repo, take(&mut root, "attachments", DIR)?, MAX_ATTACHMENTS)?;
            for (name, expected) in references.iter() {
                let record = open_attachment(repo, name.clone(), take(&mut records, name, DIR)?)?;
                let reference = record.reference()?;
                if !expected.matches(&reference) {
                    return Err(invalid());
                }
                stage.attachment(&record, &reference)?;
            }
        }
        Ok(Some(references.keys().cloned().collect()))
    }
}

fn read_bool(repo: &Repository, id: Oid) -> io::Result<bool> {
    match read_blob(repo, id, 5)?.as_slice() {
        b"true" => Ok(true),
        b"false" => Ok(false),
        _ => Err(invalid()),
    }
}

fn size(repo: &Repository, id: Oid, kind: ObjectType, max: usize) -> io::Result<usize> {
    let (len, actual) = repo
        .odb()
        .and_then(|db| db.read_header(id))
        .map_err(|_| invalid())?;
    if actual != kind || len > max {
        return Err(invalid());
    }
    Ok(len)
}

fn read_blob(repo: &Repository, id: Oid, max: usize) -> io::Result<Vec<u8>> {
    let len = size(repo, id, ObjectType::Blob, max)?;
    let blob = repo.find_blob(id).map_err(|_| invalid())?;
    if blob.content().len() != len
        || Oid::hash_object(ObjectType::Blob, blob.content()).map_err(|_| invalid())? != id
    {
        return Err(invalid());
    }
    Ok(blob.content().to_vec())
}

type Entries = BTreeMap<String, (i32, Oid)>;

fn take(entries: &mut Entries, name: &str, mode: i32) -> io::Result<Oid> {
    entries
        .remove(name)
        .filter(|(actual, _)| *actual == mode)
        .map(|(_, id)| id)
        .ok_or_else(invalid)
}

fn entries(repo: &Repository, id: Oid, max: usize) -> io::Result<Entries> {
    let len = size(repo, id, ObjectType::Tree, max * (64 + 28))?;
    let tree = repo.find_tree(id).map_err(|_| invalid())?;
    if tree.is_empty() || tree.len() > max {
        return Err(invalid());
    }
    let mut entries = Entries::new();
    let mut previous = String::new();
    let mut canonical = Vec::with_capacity(len);
    for item in &tree {
        let name = item.name().map_err(|_| invalid())?;
        let mode = item.filemode_raw();
        if name.len() > 64 || !matches!(mode, FILE | DIR) {
            return Err(invalid());
        }
        // Git compares directories with a trailing slash; the wire sorts plain IDs.
        let key = if mode == DIR {
            format!("{name}/")
        } else {
            name.to_owned()
        };
        if key <= previous || entries.insert(name.to_owned(), (mode, item.id())).is_some() {
            return Err(invalid());
        }
        previous = key;
        write!(canonical, "{mode:o} {name}\0")?;
        canonical.extend_from_slice(item.id().as_bytes());
    }
    if Oid::hash_object(ObjectType::Tree, &canonical).map_err(|_| invalid())? != id {
        return Err(invalid());
    }
    Ok(entries)
}

struct History<'a> {
    repo: &'a Repository,
    length: u32,
    pages: std::vec::IntoIter<Oid>,
    current: io::Cursor<Vec<u8>>,
}

impl<'a> History<'a> {
    fn open(repo: &'a Repository, tree: Oid) -> io::Result<Self> {
        let mut files = entries(repo, tree, MAX_PAGES)?;
        let mut pages = Vec::with_capacity(files.len());
        let mut length = 0u32;
        for index in 0..files.len() {
            let id = take(&mut files, &format!("{index:04}.jsonl"), FILE)?;
            let bytes = size(repo, id, ObjectType::Blob, MAX_PAGE)?;
            if (!files.is_empty() && bytes < PAGE) || (index != 0 && bytes == 0) {
                return Err(invalid());
            }
            length = length.checked_add(bytes as u32).ok_or_else(too_large)?;
            if bytes == 0 {
                read_blob(repo, id, 0)?;
            } else {
                pages.push(id);
            }
        }
        Ok(Self {
            repo,
            length,
            pages: pages.into_iter(),
            current: io::Cursor::default(),
        })
    }
}

impl Read for History<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if self.current.position() == self.current.get_ref().len() as u64 {
            let Some(id) = self.pages.next() else {
                return Ok(0);
            };
            let bytes = read_blob(self.repo, id, MAX_PAGE)?;
            let body = bytes.strip_suffix(b"\n").ok_or_else(invalid)?;
            if body
                .get(PAGE - 1..)
                .is_some_and(|tail| tail.contains(&b'\n'))
            {
                return Err(invalid());
            }
            self.current = io::Cursor::new(bytes);
        }
        self.current.read(buffer)
    }
}
