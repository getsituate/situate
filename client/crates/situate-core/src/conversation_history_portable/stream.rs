use std::io::{Read, Write};

use super::{
    Attachment, Attachments, Conversation, MAX_ATTACHMENT_METADATA, MAX_HISTORY, MAX_METADATA,
    Storage, attachment, invalid, io, portable_ids, portable_root, read_attachment,
    read_conversation, text, validate_portable_id,
};

const MAGIC: &[u8] = b"SITUCNV2";
const MAX_CONVERSATIONS: usize = 16_384;
const MAX_ATTACHMENTS: usize = 16_384;

pub(crate) fn capture(storage: &Storage, out: impl Write, byte_limit: u64) -> io::Result<()> {
    let root = portable_root(storage)?;
    let ids = view_ids(root.as_ref())?;
    write_view(storage, root.as_ref(), ids.as_deref(), out, byte_limit)
}

pub(super) fn view_ids(root: Option<&super::Dir>) -> io::Result<Option<Vec<String>>> {
    root.map(|dir| portable_ids(dir, MAX_CONVERSATIONS))
        .transpose()
}

pub(super) fn view_digest(
    storage: &Storage,
    root: Option<&super::Dir>,
    ids: Option<&[String]>,
    byte_limit: u64,
) -> io::Result<[u8; 32]> {
    let mut hash = DigestWriter(ring::digest::Context::new(&ring::digest::SHA256));
    write_view(storage, root, ids, &mut hash, byte_limit)?;
    Ok(hash.0.finish().as_ref().try_into().expect("SHA-256 digest"))
}

pub(crate) fn digest(storage: &Storage, byte_limit: u64) -> io::Result<[u8; 32]> {
    let root = portable_root(storage)?;
    let ids = view_ids(root.as_ref())?;
    view_digest(storage, root.as_ref(), ids.as_deref(), byte_limit)
}

struct DigestWriter(ring::digest::Context);

impl Write for DigestWriter {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.update(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn write_view(
    storage: &Storage,
    root: Option<&super::Dir>,
    ids: Option<&[String]>,
    out: impl Write,
    byte_limit: u64,
) -> io::Result<()> {
    let mut out = BoundedWriter {
        out,
        remaining: byte_limit,
    };
    out.write_all(MAGIC)?;
    out.write_all(&[u8::from(ids.is_some())])?;
    let mut attachments = Attachments::new();
    if let Some((root, ids)) = root.zip(ids) {
        let mut read_budget = usize::try_from(byte_limit).unwrap_or(usize::MAX);
        let identities = super::identities::Identities::read(root, ids)?;
        let mut order = ids
            .iter()
            .map(|id| (identities.wire(id), id))
            .collect::<Vec<_>>();
        order.sort_unstable();
        for (id, physical) in order {
            let mut chat = read_conversation(root, physical, &mut read_budget)?;
            if identities.is_mapped() {
                chat.id = id.to_owned();
                super::identities::reidentify(&mut chat.metadata, |id| {
                    identities.wire(id).to_owned()
                })?;
            }
            chat.history = super::work_history::project(&chat.history)?;
            chat.validate_profile(&mut attachments, true)?;
            if attachments.len() > MAX_ATTACHMENTS {
                return Err(too_large());
            }
            out.write_all(&[b'C', archive_byte(chat.archive)])?;
            write_field(&mut out, id.as_bytes())?;
            write_field(&mut out, chat.metadata.as_bytes())?;
            write_field(&mut out, chat.history.as_bytes())?;
        }
        for (id, expected) in attachments {
            let attachment = read_attachment(storage, id, &expected, &mut read_budget)?;
            out.write_all(b"A")?;
            write_field(&mut out, attachment.id.as_bytes())?;
            write_field(&mut out, attachment.metadata.as_bytes())?;
            write_field(&mut out, &attachment.bytes)?;
        }
    }
    out.write_all(b"E")
}

/// The destination must be a fresh, private stage. The caller must discard it on error.
pub(crate) fn restore(source: impl Read, storage: &Storage, byte_limit: u64) -> io::Result<()> {
    if storage.dir.entries()?.next().is_some() {
        return Err(invalid());
    }
    let mut input = source.take(byte_limit.saturating_add(1));
    let mut magic = [0; MAGIC.len()];
    input.read_exact(&mut magic)?;
    if magic != MAGIC {
        return Err(invalid());
    }
    let initialized = match byte(&mut input)? {
        0 => false,
        1 => true,
        _ => return Err(invalid()),
    };
    if initialized {
        storage
            .conversations_directory(true)
            .map_err(io::Error::other)?;
    }
    let mut attachments = Attachments::new();
    let mut tag = byte(&mut input)?;
    let mut previous = String::new();
    let mut count = 0;
    while tag == b'C' {
        count += 1;
        if count > MAX_CONVERSATIONS {
            return Err(too_large());
        }
        if !initialized {
            return Err(invalid());
        }
        let archive = match byte(&mut input)? {
            0 => None,
            1 => Some(false),
            2 => Some(true),
            _ => return Err(invalid()),
        };
        let id = string(&mut input, 64)?;
        validate_portable_id(&id)?;
        if id <= previous {
            return Err(invalid());
        }
        let chat = Conversation {
            id,
            metadata: string(&mut input, MAX_METADATA)?,
            history: string(&mut input, MAX_HISTORY)?,
            archive,
        };
        chat.validate_profile(&mut attachments, true)?;
        if attachments.len() > MAX_ATTACHMENTS {
            return Err(too_large());
        }
        chat.write_to_fresh_stage(storage)
            .map_err(io::Error::other)?;
        previous = chat.id;
        tag = byte(&mut input)?;
    }
    previous.clear();
    while tag == b'A' {
        let id = string(&mut input, 48)?;
        if id <= previous {
            return Err(invalid());
        }
        let expected = attachments.remove(&id).ok_or_else(invalid)?;
        let attachment = Attachment {
            id,
            metadata: string(&mut input, MAX_ATTACHMENT_METADATA)?,
            bytes: field(&mut input, attachment::MAX_ATTACHMENT_BYTES)?,
        };
        let reference = attachment.reference()?;
        if !expected.matches(&reference) {
            return Err(invalid());
        }
        storage
            .write_attachment_record(
                &reference,
                attachment.metadata.as_bytes(),
                &attachment.bytes,
            )
            .map_err(io::Error::other)?;
        previous = attachment.id;
        tag = byte(&mut input)?;
    }
    if tag != b'E' || !attachments.is_empty() || input.read(&mut [0])? != 0 {
        return Err(invalid());
    }
    if input.limit() == 0 {
        return Err(too_large());
    }
    Ok(())
}

fn archive_byte(archive: Option<bool>) -> u8 {
    match archive {
        None => 0,
        Some(false) => 1,
        Some(true) => 2,
    }
}

fn byte(input: &mut impl Read) -> io::Result<u8> {
    let mut value = [0];
    input.read_exact(&mut value)?;
    Ok(value[0])
}

fn field(input: &mut impl Read, max: usize) -> io::Result<Vec<u8>> {
    let mut length = [0; 4];
    input.read_exact(&mut length)?;
    let length = u32::from_be_bytes(length) as usize;
    if length > max {
        return Err(too_large());
    }
    let mut bytes = vec![0; length];
    input.read_exact(&mut bytes)?;
    Ok(bytes)
}

fn string(input: &mut impl Read, max: usize) -> io::Result<String> {
    text(field(input, max)?)
}

fn write_field(out: &mut impl Write, bytes: &[u8]) -> io::Result<()> {
    let length = u32::try_from(bytes.len()).map_err(|_| too_large())?;
    out.write_all(&length.to_be_bytes())?;
    out.write_all(bytes)
}

struct BoundedWriter<W> {
    out: W,
    remaining: u64,
}

impl<W: Write> Write for BoundedWriter<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if buf.len() as u64 > self.remaining {
            return Err(too_large());
        }
        let bytes = self.out.write(buf)?;
        self.remaining -= bytes as u64;
        Ok(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.out.flush()
    }
}

#[derive(Debug)]
struct StreamLimitExceeded;

impl std::fmt::Display for StreamLimitExceeded {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("Portable conversation stream exceeds its limits")
    }
}

impl std::error::Error for StreamLimitExceeded {}

pub(crate) fn is_limit_error(error: &io::Error) -> bool {
    error
        .get_ref()
        .is_some_and(|source| source.is::<StreamLimitExceeded>())
}

fn too_large() -> io::Error {
    io::Error::new(io::ErrorKind::FileTooLarge, StreamLimitExceeded)
}
