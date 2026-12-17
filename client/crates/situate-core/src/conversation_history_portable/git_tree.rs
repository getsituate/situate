use super::*;
use git2::{ObjectType, Oid, Repository, TreeBuilder};
use std::collections::BTreeMap;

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
    write_tree(repo, source, byte_limit, Projection::VerifyPortable)
}

pub(crate) fn write_checkpoint(
    repo: &Repository,
    source: impl Read,
    byte_limit: u64,
) -> io::Result<Oid> {
    write_tree(repo, source, byte_limit, Projection::VerifyCheckpoint)
}

fn write_tree(
    repo: &Repository,
    source: impl Read,
    byte_limit: u64,
    verify: Projection,
) -> io::Result<Oid> {
    let mut store = Store {
        repo,
        root: builder(repo)?,
        chats: builder(repo)?,
        attachments: builder(repo)?,
    };
    decode_stream(source, byte_limit, &mut store, verify)?;
    if !store.chats.is_empty() {
        subtree(&mut store.root, "chats", &store.chats)?;
    }
    if !store.attachments.is_empty() {
        subtree(&mut store.root, "attachments", &store.attachments)?;
    }
    store.root.write().map_err(io::Error::other)
}

fn builder(repo: &Repository) -> io::Result<TreeBuilder<'_>> {
    repo.treebuilder(None).map_err(io::Error::other)
}

fn subtree(parent: &mut TreeBuilder<'_>, name: &str, child: &TreeBuilder<'_>) -> io::Result<()> {
    let id = child.write().map_err(io::Error::other)?;
    parent.insert(name, id, DIR).map_err(io::Error::other)?;
    Ok(())
}

fn blob(repo: &Repository, tree: &mut TreeBuilder<'_>, name: &str, data: &[u8]) -> io::Result<()> {
    let id = repo.blob(data).map_err(io::Error::other)?;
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
        subtree(&mut chat, "history", &pages.tree)?;
        blob(self.repo, &mut chat, "metadata.json", metadata.as_bytes())?;
        if let Some(value) = archive {
            blob(self.repo, &mut chat, "archive.json", boolean(value))?;
        }
        subtree(&mut self.chats, id, &chat)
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
        subtree(&mut self.attachments, &record.id, &files)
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
    read_tree(repo, tree, out, byte_limit, Projection::VerifyPortable)
}

/// Ancestors are never materialized as live chats. Accept only the same
/// payload-free migration markers that the local checkpoint writer emits.
pub(crate) fn validate_ancestor(repo: &Repository, tree: Oid, byte_limit: u64) -> io::Result<()> {
    read_tree(
        repo,
        tree,
        io::sink(),
        byte_limit,
        Projection::VerifyCheckpoint,
    )
}

fn read_tree(
    repo: &Repository,
    tree: Oid,
    out: impl Write,
    byte_limit: u64,
    verify: Projection,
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
    if initialized && root.contains_key("chats") {
        let chats = entries(repo, take(&mut root, "chats", DIR)?, MAX_CONVERSATIONS)?;
        for (id, (mode, oid)) in chats {
            validate_portable_id(&id)?;
            if mode != DIR {
                return Err(invalid());
            }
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
            let length = u64::from(history.length);
            write_chat_header(&mut out, &id, &metadata, archive, length)?;
            if length >= out.remaining {
                return Err(too_large());
            }
            validate_history(
                &id,
                &metadata,
                Lines::new(history, length),
                &mut attachments,
                verify,
                &mut out,
            )?;
        }
    }
    if !attachments.is_empty() {
        let mut records = entries(
            repo,
            take(&mut root, "attachments", DIR)?,
            attachments.len(),
        )?;
        for (id, expected) in attachments {
            let mut files = entries(repo, take(&mut records, &id, DIR)?, 2)?;
            let record = Attachment {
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
            };
            if !expected.matches(&record.reference()?) {
                return Err(invalid());
            }
            write_attachment(&mut out, &record)?;
        }
    }
    if !root.is_empty() {
        return Err(invalid());
    }
    out.write_all(b"E")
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
