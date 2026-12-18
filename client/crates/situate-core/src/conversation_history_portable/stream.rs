use std::io::{BufRead, BufReader, BufWriter, Read, Seek, Write};

use super::{
    Attachment, Attachments, Dir, MAX_ATTACHMENT_METADATA, MAX_JSON_VALUES, MAX_METADATA, Storage,
    attachment, file, graph::Graph, invalid, io, open_dir, parse, portable_ids, portable_root,
    read, read_archive, read_attachment, text, validate_line, validate_metadata,
    validate_portable_id, verify_graph, work_history, write_metadata,
};

#[path = "git_tree.rs"]
pub(crate) mod git_tree;

const MAGIC: &[u8] = b"SITUCNV2";
// Budget the ordered identifier and dependency tables independently of
// the payload stream. IDs are at most 64 bytes; attachment names at most
// 1024. The decoder only needs the preceding conversation ID for ordering.
const MAX_CONVERSATIONS: usize = (16 << 20) / (64 + size_of::<String>());
pub(super) const MAX_ATTACHMENTS: usize =
    (64 << 20) / (1024 + 48 + size_of::<super::AttachmentUse>());

pub(crate) fn capture(storage: &Storage, out: impl Write, byte_limit: u64) -> io::Result<()> {
    capture_with(storage, out, byte_limit, Projection::Portable)
}

#[derive(Clone, Copy)]
pub(crate) enum Projection {
    Portable,
    Checkpoint,
    VerifyPortable,
    VerifyCheckpoint,
}

impl Projection {
    fn apply(self, value: &mut super::Value) -> io::Result<bool> {
        match self {
            Self::Portable => work_history::project(value),
            Self::Checkpoint => work_history::checkpoint(value),
            Self::VerifyPortable | Self::VerifyCheckpoint => Ok(false),
        }
    }

    fn local(self) -> bool {
        matches!(self, Self::Checkpoint | Self::VerifyCheckpoint)
    }
}

pub(crate) fn checkpoint(storage: &Storage, out: impl Write, byte_limit: u64) -> io::Result<()> {
    capture_with(storage, out, byte_limit, Projection::Checkpoint)
}

fn capture_with(
    storage: &Storage,
    out: impl Write,
    byte_limit: u64,
    project: Projection,
) -> io::Result<()> {
    let root = portable_root(storage)?;
    let ids = view_ids(root.as_ref())?;
    write_view(
        storage,
        root.as_ref(),
        ids.as_deref(),
        out,
        byte_limit,
        project,
    )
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
    let mut meter = Meter::new(io::sink());
    write_view(
        storage,
        root,
        ids,
        &mut meter,
        byte_limit,
        Projection::Portable,
    )?;
    Ok(meter.finish().1)
}

pub(crate) fn digest(storage: &Storage, byte_limit: u64) -> io::Result<[u8; 32]> {
    let root = portable_root(storage)?;
    let ids = view_ids(root.as_ref())?;
    view_digest(storage, root.as_ref(), ids.as_deref(), byte_limit)
}

fn write_view(
    storage: &Storage,
    root: Option<&super::Dir>,
    ids: Option<&[String]>,
    out: impl Write,
    byte_limit: u64,
    project: Projection,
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
            let mut chat = Chat::read(root, physical, &mut read_budget)?;
            if identities.is_mapped() {
                super::identities::reidentify(&mut chat.metadata, |id| {
                    identities.wire(id).to_owned()
                })?;
            }
            chat.write(id, &mut attachments, &mut out, project)?;
        }
        for (id, expected) in attachments {
            let attachment = read_attachment(storage, id, &expected, &mut read_budget)?;
            write_attachment(&mut out, &attachment)?;
        }
    }
    out.write_all(b"E")
}

/// The destination must be a fresh, private stage. The caller must discard it on error.
pub(crate) fn restore(source: impl Read, storage: &Storage, byte_limit: u64) -> io::Result<()> {
    if storage.dir.entries()?.next().is_some() {
        return Err(invalid());
    }
    decode_stream(
        source,
        byte_limit,
        &mut Stage(storage),
        Projection::VerifyPortable,
    )
}

trait Destination {
    fn initialize(&mut self, initialized: bool) -> io::Result<()>;
    fn chat(
        &mut self,
        id: &str,
        metadata: &str,
        archive: Option<bool>,
        history: impl FnOnce(&mut dyn Write) -> io::Result<()>,
    ) -> io::Result<()>;
    fn attachment(
        &mut self,
        record: &Attachment,
        reference: &super::AttachmentRef,
    ) -> io::Result<()>;
}

struct Stage<'a>(&'a Storage);

impl Destination for Stage<'_> {
    fn initialize(&mut self, initialized: bool) -> io::Result<()> {
        if initialized {
            self.0
                .conversations_directory(true)
                .map_err(io::Error::other)?;
        }
        Ok(())
    }

    fn chat(
        &mut self,
        id: &str,
        metadata: &str,
        archive: Option<bool>,
        history: impl FnOnce(&mut dyn Write) -> io::Result<()>,
    ) -> io::Result<()> {
        let dir = self
            .0
            .conversation_dir(id, true)
            .map_err(io::Error::other)?
            .ok_or_else(invalid)?;
        let file = file(&dir, "history.jsonl", true, true)
            .map_err(io::Error::other)?
            .ok_or_else(invalid)?;
        let mut output = BufWriter::new(file);
        history(&mut output)?;
        output.flush()?;
        output.get_ref().sync_all()?;
        write_metadata(&dir, metadata, archive).map_err(io::Error::other)
    }

    fn attachment(
        &mut self,
        record: &Attachment,
        reference: &super::AttachmentRef,
    ) -> io::Result<()> {
        self.0
            .write_attachment_record(reference, record.metadata.as_bytes(), &record.bytes)
            .map_err(io::Error::other)
    }
}

fn decode_stream(
    source: impl Read,
    byte_limit: u64,
    destination: &mut impl Destination,
    verify: Projection,
) -> io::Result<()> {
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
    destination.initialize(initialized)?;
    let mut attachments = Attachments::new();
    let mut tag = byte(&mut input)?;
    let mut previous = String::new();
    while tag == b'C' {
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
        let metadata = string(&mut input, MAX_METADATA)?;
        let length = field_length(&mut input)? as u64;
        if length >= input.limit() {
            return Err(invalid());
        }
        destination.chat(&id, &metadata, archive, |output| {
            validate_history(
                &id,
                &metadata,
                Lines::new(&mut input, length),
                &mut attachments,
                verify,
                output,
            )?;
            Ok(())
        })?;
        previous = id;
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
        destination.attachment(&attachment, &reference)?;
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

const MAX_ENTRY_BYTES: u64 = 4 * 1024 * 1024;

pub(super) fn history_file(dir: &Dir) -> io::Result<(cap_std::fs::File, u64)> {
    let history = file(dir, "history.jsonl", false, false)
        .map_err(io::Error::other)?
        .ok_or_else(invalid)?;
    let info = history.metadata()?;
    if situate_host::fs::executable(&info)
        || !situate_host::fs::enforce_single_link_on_write(&history)?
    {
        return Err(invalid());
    }
    Ok((history, info.len()))
}

pub(super) struct Chat {
    pub(super) metadata: String,
    pub(super) archive: Option<bool>,
    pub(super) history: cap_std::fs::File,
    pub(super) length: u64,
}

impl Chat {
    pub(super) fn read(root: &Dir, id: &str, remaining: &mut usize) -> io::Result<Self> {
        let dir = open_dir(root, id, false)
            .map_err(io::Error::other)?
            .ok_or_else(invalid)?;
        let archive = read_archive(&dir, remaining)?;
        let metadata = text(read(&dir, "metadata.json", MAX_METADATA, remaining)?)?;
        let (history, length) = history_file(&dir)?;
        let bytes = u32::try_from(length).map_err(|_| too_large())? as usize;
        *remaining = remaining.checked_sub(bytes).ok_or_else(too_large)?;
        Ok(Self {
            metadata,
            archive,
            history,
            length,
        })
    }

    pub(super) fn lines(&mut self) -> io::Result<Lines<&mut cap_std::fs::File>> {
        self.history.rewind()?;
        Ok(Lines::new(&mut self.history, self.length))
    }

    pub(super) fn validate(&mut self, id: &str, attachments: &mut Attachments) -> io::Result<()> {
        self.history.rewind()?;
        validate_history(
            id,
            &self.metadata,
            Lines::new(&mut self.history, self.length),
            attachments,
            Projection::VerifyPortable,
            io::sink(),
        )?;
        Ok(())
    }

    fn write(
        &mut self,
        id: &str,
        attachments: &mut Attachments,
        out: &mut impl Write,
        project: Projection,
    ) -> io::Result<()> {
        let mut measured = Meter::new(io::sink());
        let projected = validate_history(
            id,
            &self.metadata,
            Lines::new(&mut self.history, self.length),
            attachments,
            project,
            &mut measured,
        )?;
        let (length, expected) = measured.finish();
        write_chat_header(out, id, &self.metadata, self.archive, length)?;
        let mut output = BoundedWriter {
            out: Meter::new(out),
            remaining: length,
        };
        self.history.rewind()?;
        // The V2 length precedes the history. Check that the second read emits the bytes measured above.
        if projected {
            let mut lines = Lines::new(&mut self.history, self.length);
            let mut projected = Vec::new();
            while let Some(line) = lines.next()? {
                let mut value = parse_line(line)?;
                let changed = project.apply(&mut value)?;
                output.write_all(projected_bytes(line, changed, &value, &mut projected)?)?;
            }
        } else {
            io::copy(&mut (&mut self.history).take(self.length), &mut output)?;
        }
        if output.out.finish() != (length, expected)
            || self.history.metadata()?.len() != self.length
        {
            return Err(io::Error::other(
                "Conversation history changed during capture",
            ));
        }
        Ok(())
    }

    #[cfg(target_os = "macos")]
    pub(super) fn copy_into(mut self, storage: &Storage, id: &str) -> io::Result<()> {
        let dir = storage
            .conversation_dir(id, true)
            .map_err(io::Error::other)?
            .ok_or_else(invalid)?;
        let mut history = file(&dir, "history.jsonl", true, true)
            .map_err(io::Error::other)?
            .ok_or_else(invalid)?;
        self.history.rewind()?;
        if io::copy(&mut self.history.take(self.length), &mut history)? != self.length {
            return Err(invalid());
        }
        history.sync_all()?;
        write_metadata(&dir, &self.metadata, self.archive).map_err(io::Error::other)
    }
}

pub(super) struct Lines<R> {
    input: BufReader<io::Take<R>>,
    line: Vec<u8>,
}

impl<R: Read> Lines<R> {
    pub(super) fn new(input: R, length: u64) -> Self {
        Self {
            input: BufReader::new(input.take(length)),
            line: Vec::new(),
        }
    }

    // Unlike lines(), keep the terminator so exact snapshots also preserve original formatting.
    pub(super) fn next(&mut self) -> io::Result<Option<&[u8]>> {
        self.line.clear();
        if (&mut self.input)
            .take(MAX_ENTRY_BYTES + 1)
            .read_until(b'\n', &mut self.line)?
            == 0
        {
            return if self.input.get_ref().limit() == 0 {
                Ok(None)
            } else {
                Err(invalid())
            };
        }
        if self.line.len() as u64 > MAX_ENTRY_BYTES {
            return Err(too_large());
        }
        if self.line.last() != Some(&b'\n') {
            return Err(invalid());
        }
        Ok(Some(&self.line))
    }
}

fn parse_line(line: &[u8]) -> io::Result<super::Value> {
    let mut values = MAX_JSON_VALUES;
    parse(
        std::str::from_utf8(line).map_err(|_| invalid())?,
        &mut values,
    )
}

fn projected_bytes<'a>(
    line: &'a [u8],
    changed: bool,
    value: &super::Value,
    buffer: &'a mut Vec<u8>,
) -> io::Result<&'a [u8]> {
    if !changed {
        return Ok(line);
    }
    buffer.clear();
    serde_json::to_writer(&mut *buffer, value).map_err(io::Error::other)?;
    buffer.push(b'\n');
    if buffer.len() as u64 > MAX_ENTRY_BYTES {
        return Err(too_large());
    }
    Ok(buffer)
}

fn validate_history(
    id: &str,
    metadata: &str,
    mut lines: Lines<impl Read>,
    attachments: &mut Attachments,
    project: Projection,
    mut out: impl Write,
) -> io::Result<bool> {
    let mut budget = MAX_JSON_VALUES;
    let metadata = validate_metadata(id, metadata, attachments, true, &mut budget)?;
    let mut graph = Graph::default();
    let mut changed = false;
    let mut buffer = Vec::new();
    while let Some(line) = lines.next()? {
        let mut value = parse_line(line)?;
        let projected = project.apply(&mut value)?;
        let bytes = projected_bytes(line, projected, &value, &mut buffer)?;
        validate_line(value, &mut graph, attachments, true, project.local())?;
        out.write_all(bytes)?;
        changed |= projected;
    }
    verify_graph(&graph, &metadata)?;
    Ok(changed)
}

struct Meter<W> {
    out: W,
    digest: ring::digest::Context,
    length: u64,
}

impl<W> Meter<W> {
    fn new(out: W) -> Self {
        Self {
            out,
            digest: ring::digest::Context::new(&ring::digest::SHA256),
            length: 0,
        }
    }

    fn finish(self) -> (u64, [u8; 32]) {
        (
            self.length,
            self.digest
                .finish()
                .as_ref()
                .try_into()
                .expect("SHA-256 digest"),
        )
    }
}

impl<W: Write> Write for Meter<W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let count = self.out.write(bytes)?;
        self.length += count as u64;
        self.digest.update(&bytes[..count]);
        Ok(count)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.out.flush()
    }
}

fn write_attachment(out: &mut impl Write, attachment: &Attachment) -> io::Result<()> {
    out.write_all(b"A")?;
    write_field(out, attachment.id.as_bytes())?;
    write_field(out, attachment.metadata.as_bytes())?;
    write_field(out, &attachment.bytes)
}

fn write_chat_header(
    out: &mut impl Write,
    id: &str,
    metadata: &str,
    archive: Option<bool>,
    length: u64,
) -> io::Result<()> {
    out.write_all(&[b'C', archive_byte(archive)])?;
    write_field(out, id.as_bytes())?;
    write_field(out, metadata.as_bytes())?;
    out.write_all(
        &u32::try_from(length)
            .map_err(|_| too_large())?
            .to_be_bytes(),
    )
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

fn field_length(input: &mut impl Read) -> io::Result<u32> {
    let mut length = [0; 4];
    input.read_exact(&mut length)?;
    Ok(u32::from_be_bytes(length))
}

fn field(input: &mut impl Read, max: usize) -> io::Result<Vec<u8>> {
    let length = field_length(input)? as usize;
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

pub(super) fn too_large() -> io::Error {
    io::Error::new(io::ErrorKind::FileTooLarge, StreamLimitExceeded)
}
