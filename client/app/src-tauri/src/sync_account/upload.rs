use std::{
    fs::File,
    io::{self, Read, Seek, Write},
    num::NonZeroU64,
    path::Path,
};

use sha2::{Digest as _, Sha256};
use situate_core::{
    ai_storage::Storage,
    content::{ContentError, ContentStore, GitHistorySelection, portable_drafts},
    sync_git_snapshot::CapturedGitHistory,
    sync_portable_conversations, sync_portable_inventory, sync_portable_plugins,
};
use situate_sync_protocol::{
    Digest, Error as ProtocolError, Head, Id, MAX_PAYLOAD_REFS, ParsedUnit, Scope, SealedUnit,
    UnitPosition, UnitRef,
    manifest::{Chunk, Export, Manifest, ManifestError, Payload, RetainedRoot},
    seal,
};
use zeroize::Zeroizing;

use super::portable::{
    CONVERSATION_STREAM_VERSION, CONVERSATIONS, EXPORT_BYTE_LIMITS, FILE_DRAFTS, MAX_STAGED_BYTES,
    PACK_LIMITS, PLUGINS, SINGLETON_EXPORT_ID, WORKSPACE_HEADER, manifest_policy, staging_dir,
};

pub(crate) mod publication;

const CHUNK_BYTES: u64 = 4 * 1024 * 1024;

#[derive(Debug)]
pub(crate) enum PrepareError {
    Storage(io::Error),
    Protocol(ProtocolError),
    Manifest(ManifestError),
    Content(ContentError),
    Migration(situate_migrations::MigrationError),
    Session(String),
    SourceChanged,
    Capacity,
    EmptyPayload,
}

impl From<io::Error> for PrepareError {
    fn from(error: io::Error) -> Self {
        Self::Storage(error)
    }
}

impl From<ProtocolError> for PrepareError {
    fn from(error: ProtocolError) -> Self {
        Self::Protocol(error)
    }
}

pub(crate) struct WorkspaceRecords {
    pub(crate) header: Vec<u8>,
    pub(crate) conversations: ConversationExport,
    pub(crate) plugins: Vec<u8>,
    pub(crate) file_drafts: Vec<u8>,
}

pub(crate) struct ConversationExport {
    file: File,
    pub(crate) digest: Digest,
}

impl ConversationExport {
    fn capture(storage: &Storage, staging: &Path) -> io::Result<Self> {
        let mut file = tempfile::tempfile_in(staging)?;
        let digest = stream_conversations(storage, &mut file)?;
        Ok(Self { file, digest })
    }

    fn matches(&self, storage: &Storage) -> io::Result<bool> {
        Ok(stream_conversations(storage, io::sink())? == self.digest)
    }

    pub(crate) fn stage(
        &self,
        private_staging: &Path,
    ) -> io::Result<sync_portable_conversations::StagedConversations> {
        let mut file = &self.file;
        file.rewind()?;
        sync_portable_conversations::reconstruct_stream(file, private_staging, MAX_STAGED_BYTES)
    }

    #[cfg(test)]
    pub(crate) fn empty_fixture() -> Self {
        let bytes = b"SITUCNV2\0E";
        let mut file = tempfile::tempfile().unwrap();
        file.write_all(bytes).unwrap();
        Self {
            file,
            digest: Sha256::digest(bytes).into(),
        }
    }
}

fn stream_conversations(storage: &Storage, out: impl Write) -> io::Result<Digest> {
    let mut hash = Sha256::new();
    let out = HashWriter {
        out,
        hash: &mut hash,
    };
    sync_portable_conversations::capture_stream(storage, out, MAX_STAGED_BYTES)?;
    Ok(hash.finalize().into())
}

struct HashWriter<'a, W> {
    out: W,
    hash: &'a mut Sha256,
}

impl<W: Write> Write for HashWriter<'_, W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let len = self.out.write(bytes)?;
        self.hash.update(&bytes[..len]);
        Ok(len)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.out.flush()
    }
}

pub(crate) struct SealContext<'a> {
    pub(crate) scope: Scope,
    pub(crate) epoch: NonZeroU64,
    pub(crate) content_key: &'a [u8; 32],
    pub(crate) revision: Id,
    pub(crate) parent: Option<Id>,
}

/// Private ciphertext prepared for a single proposed head. The caller must
/// durably journal the proposal and its exact bytes before submitting any mutation.
pub(crate) struct PreparedRevision {
    pub(crate) head: Head,
    #[cfg(target_os = "macos")]
    pub(super) owner_states: situate_core::sync_reconciliation::OwnerStates,
    pub(crate) units: Vec<PreparedUnit>,
    scope: Scope,
    epoch: NonZeroU64,
    parent: Option<Id>,
    _staging: tempfile::TempDir,
}

pub(crate) struct PreparedUnit {
    pub(crate) reference: UnitRef,
    epoch: NonZeroU64,
    file: tempfile::NamedTempFile,
}

impl PreparedUnit {
    pub(crate) fn read(&mut self) -> Result<Vec<u8>, PrepareError> {
        let file = self.file.as_file_mut();
        file.rewind()?;
        let length = self.reference.byte_length();
        let mut bytes = Vec::with_capacity(length);
        file.take(length as u64 + 1).read_to_end(&mut bytes)?;
        ParsedUnit::parse(&bytes, self.epoch, self.reference.id)?
            .verify_reference(&self.reference)?;
        Ok(bytes)
    }
}

/// Capture from the same closed workspace under the content writer's ownership.
/// The caller must keep other workspace owners and external editors quiescent.
/// A changed or unsupported domain prevents preparing the entire revision.
pub(crate) fn prepare_closed_workspace(
    ctx: SealContext<'_>,
    workspace: &Path,
    workspace_id: &str,
    data: &Path,
    available_ciphertext_bytes: u64,
) -> Result<PreparedRevision, PrepareError> {
    let source = workspace.canonicalize()?;
    let lease =
        situate_migrations::lock_current_exclusively(&source).map_err(PrepareError::Migration)?;
    sync_portable_inventory::validate_workspace_inventory(&source)?;
    let marker = source.join(".situate");
    let capture_dir = staging_dir(data, ".sync-capture-")?;
    let history =
        ContentStore::open_existing_history(&source, &marker).map_err(PrepareError::Content)?;
    let records = WorkspaceRecords::capture(&source, workspace_id, capture_dir.path())?;
    let pack = history
        .capture_git_history(
            &source,
            capture_dir.path(),
            available_ciphertext_bytes.min(PACK_LIMITS.pack_bytes),
        )
        .map_err(PrepareError::Content)?;
    if !records.matches(&source, workspace_id)? {
        return Err(PrepareError::SourceChanged);
    }
    sync_portable_inventory::validate_workspace_inventory(&source)?;
    lease.validate().map_err(PrepareError::Migration)?;
    seal_revision(ctx, pack, records, data, available_ciphertext_bytes)
}

impl WorkspaceRecords {
    pub(in crate::sync_account) fn digests(&self) -> [Digest; 4] {
        [
            Sha256::digest(&self.header).into(),
            self.conversations.digest,
            Sha256::digest(&self.plugins).into(),
            Sha256::digest(&self.file_drafts).into(),
        ]
    }

    fn capture(source: &Path, workspace_id: &str, staging: &Path) -> Result<Self, PrepareError> {
        let storage = Storage::open(source, workspace_id).map_err(io::Error::other)?;
        Ok(Self {
            header: sync_portable_inventory::capture_header(source)?,
            conversations: ConversationExport::capture(&storage, staging)?,
            plugins: sync_portable_plugins::capture(source)?,
            file_drafts: portable_drafts::capture(source).map_err(PrepareError::Content)?,
        })
    }

    fn matches(&self, source: &Path, workspace_id: &str) -> Result<bool, PrepareError> {
        let storage = Storage::open(source, workspace_id).map_err(io::Error::other)?;
        Ok(
            self.header == sync_portable_inventory::capture_header(source)?
                && self.conversations.matches(&storage)?
                && self.plugins == sync_portable_plugins::capture(source)?
                && self.file_drafts
                    == portable_drafts::capture(source).map_err(PrepareError::Content)?,
        )
    }
}

pub(in crate::sync_account) struct OpenWorkspaceCapture {
    pub(in crate::sync_account) git: GitHistorySelection,
    pub(in crate::sync_account) records: WorkspaceRecords,
}

pub(in crate::sync_account) struct WorkspaceCapture {
    pub(in crate::sync_account) snapshot: OpenWorkspaceCapture,
    pub(in crate::sync_account) staging: tempfile::TempDir,
}

impl WorkspaceCapture {
    pub(in crate::sync_account) fn seal(
        self,
        ctx: SealContext<'_>,
        data: &Path,
        available_ciphertext_bytes: u64,
    ) -> Result<PreparedRevision, PrepareError> {
        let pack = self
            .snapshot
            .git
            .export(available_ciphertext_bytes.min(PACK_LIMITS.pack_bytes))
            .map_err(PrepareError::Content)?;
        let prepared = seal_revision(
            ctx,
            pack,
            self.snapshot.records,
            data,
            available_ciphertext_bytes,
        )?;
        drop(self.staging);
        Ok(prepared)
    }
}

impl OpenWorkspaceCapture {
    pub(in crate::sync_account) fn observe(
        source: &Path,
        workspace_id: &str,
        store: &ContentStore,
        staging: &Path,
    ) -> Result<Self, PrepareError> {
        sync_portable_inventory::validate_workspace_inventory(source)?;
        Ok(Self {
            git: store
                .select_git_history(source, staging)
                .map_err(PrepareError::Content)?,
            records: WorkspaceRecords::capture(source, workspace_id, staging)?,
        })
    }

    pub(in crate::sync_account) fn verify(
        &self,
        source: &Path,
        workspace_id: &str,
        store: &ContentStore,
    ) -> Result<(), PrepareError> {
        sync_portable_inventory::validate_workspace_inventory(source)?;
        if !self.records.matches(source, workspace_id)?
            || !store
                .git_selection_is_current(&self.git)
                .map_err(PrepareError::Content)?
        {
            return Err(PrepareError::SourceChanged);
        }
        Ok(())
    }
}

/// Prepares private ciphertext only. The caller must authorize the session again
/// before dispatch; the workspace may close or receive further edits after capture.
pub(crate) fn prepare_open_workspace(
    workspaces: &crate::workspaces::Workspaces,
    window: &str,
    authorization: &crate::workspaces::AuthorizationSession,
    quit_pending: impl Fn() -> bool,
    ctx: SealContext<'_>,
    data: &Path,
    available_ciphertext_bytes: u64,
) -> Result<PreparedRevision, PrepareError> {
    let capture = capture_open_workspace(workspaces, window, authorization, &quit_pending, data)?;
    let prepared = capture.seal(ctx, data, available_ciphertext_bytes)?;
    workspaces
        .with_authorized_control(window, authorization, quit_pending, || {
            authorization.check_sync_capture_open()?;
            Ok(prepared)
        })
        .map_err(PrepareError::Session)
}

pub(in crate::sync_account) fn capture_open_workspace(
    workspaces: &crate::workspaces::Workspaces,
    window: &str,
    authorization: &crate::workspaces::AuthorizationSession,
    quit_pending: impl Fn() -> bool,
    data: &Path,
) -> Result<WorkspaceCapture, PrepareError> {
    let staging = staging_dir(data, ".sync-capture-")?;
    let snapshot = workspaces.with_sync_capture(
        window,
        authorization,
        &quit_pending,
        |source, workspace_id, store| {
            OpenWorkspaceCapture::observe(source, workspace_id, store, staging.path())
        },
    )?;
    workspaces.with_sync_capture(
        window,
        authorization,
        quit_pending,
        |source, workspace_id, store| snapshot.verify(source, workspace_id, store),
    )?;
    Ok(WorkspaceCapture { snapshot, staging })
}

pub(crate) fn seal_revision(
    ctx: SealContext<'_>,
    mut git: CapturedGitHistory,
    records: WorkspaceRecords,
    data: &Path,
    available_ciphertext_bytes: u64,
) -> Result<PreparedRevision, PrepareError> {
    let mut output = Output {
        ctx,
        remaining: available_ciphertext_bytes.min(MAX_STAGED_BYTES),
        dir: staging_dir(data, ".sync-upload-")?,
        units: Vec::new(),
    };
    let pack = output.seal_payload(&mut git.pack, PACK_LIMITS.pack_bytes)?;
    let WorkspaceRecords {
        header,
        conversations,
        plugins,
        file_drafts,
    } = records;
    let header = output.seal_bundle(WORKSPACE_HEADER, header, EXPORT_BYTE_LIMITS[0])?;
    let mut stream = conversations.file;
    stream.rewind()?;
    let payload = output.seal_payload(&mut stream, MAX_STAGED_BYTES)?;
    if payload.digest != conversations.digest {
        return Err(PrepareError::SourceChanged);
    }
    let conversations = Export {
        format: CONVERSATIONS,
        version: CONVERSATION_STREAM_VERSION,
        id: SINGLETON_EXPORT_ID,
        payload,
    };
    let plugins = output.seal_bundle(PLUGINS, plugins, EXPORT_BYTE_LIMITS[2])?;
    let drafts = output.seal_bundle(FILE_DRAFTS, file_drafts, EXPORT_BYTE_LIMITS[3])?;
    let exports = vec![header, conversations, plugins, drafts];
    let manifest = Manifest {
        revision: output.ctx.revision,
        parent: output.ctx.parent,
        active: git
            .roots
            .active
            .as_bytes()
            .try_into()
            .expect("Git SHA-1 object ID"),
        retained: git
            .roots
            .retained
            .into_iter()
            .map(|(name, oid)| RetainedRoot {
                name,
                commit: oid.as_bytes().try_into().expect("Git SHA-1 object ID"),
            })
            .collect(),
        packs: vec![pack],
        exports,
    };
    let policy = manifest_policy(available_ciphertext_bytes.min(MAX_STAGED_BYTES));
    let plaintext = Zeroizing::new(manifest.encode(&policy).map_err(PrepareError::Manifest)?);
    let mut references: Vec<_> = output.units.iter().map(|unit| unit.reference).collect();
    references.sort_unstable_by_key(|reference| reference.id);
    let manifest_ref = output.seal_unit(UnitPosition::Manifest, &plaintext)?;
    Ok(PreparedRevision {
        head: Head::new(output.ctx.revision, manifest_ref, references)?,
        #[cfg(target_os = "macos")]
        owner_states: super::setup::exchange::fingerprint::manifest(&manifest)?,
        units: output.units,
        scope: output.ctx.scope,
        epoch: output.ctx.epoch,
        parent: output.ctx.parent,
        _staging: output.dir,
    })
}

struct Output<'a> {
    ctx: SealContext<'a>,
    remaining: u64,
    dir: tempfile::TempDir,
    units: Vec<PreparedUnit>,
}

impl Output<'_> {
    fn seal_bundle(
        &mut self,
        format: u64,
        bytes: Vec<u8>,
        limit: u64,
    ) -> Result<Export, PrepareError> {
        let bytes = Zeroizing::new(bytes);
        let payload = self.seal_payload(&mut bytes.as_slice(), limit)?;
        Ok(Export {
            format,
            version: 1,
            id: SINGLETON_EXPORT_ID,
            payload,
        })
    }

    fn seal_payload(
        &mut self,
        source: &mut impl Read,
        max_payload_bytes: u64,
    ) -> Result<Payload, PrepareError> {
        let mut chunks = Vec::new();
        let mut byte_length = 0;
        let mut digest = Sha256::new();
        loop {
            let mut plaintext = Zeroizing::new(Vec::new());
            // A one-byte probe at the budget boundary distinguishes EOF from more content.
            let remaining = self.remaining.min(max_payload_bytes - byte_length);
            let read_limit = remaining.saturating_add(1).min(CHUNK_BYTES);
            (&mut *source)
                .take(read_limit)
                .read_to_end(&mut plaintext)?;
            if plaintext.is_empty() {
                break;
            }
            if plaintext.len() as u64 > remaining || self.units.len() == MAX_PAYLOAD_REFS {
                return Err(PrepareError::Capacity);
            }
            let unit = self.seal_unit(UnitPosition::Payload(chunks.len() as u64), &plaintext)?;
            byte_length += plaintext.len() as u64;
            digest.update(&*plaintext);
            chunks.push(Chunk {
                origin: self.ctx.revision,
                unit,
            });
        }
        if chunks.is_empty() {
            return Err(PrepareError::EmptyPayload);
        }
        Ok(Payload {
            byte_length,
            digest: digest.finalize().into(),
            chunks,
        })
    }

    fn seal_unit(
        &mut self,
        position: UnitPosition,
        plaintext: &[u8],
    ) -> Result<UnitRef, PrepareError> {
        let SealedUnit {
            reference, bytes, ..
        } = seal(
            &self.ctx.scope,
            self.ctx.epoch,
            self.ctx.content_key,
            self.ctx.revision,
            position,
            plaintext,
        )?;
        let remaining = self
            .remaining
            .checked_sub(bytes.len() as u64)
            .ok_or(PrepareError::Capacity)?;
        let mut file = tempfile::NamedTempFile::new_in(self.dir.path())?;
        file.write_all(&bytes)?;
        self.units.push(PreparedUnit {
            reference,
            epoch: self.ctx.epoch,
            file,
        });
        self.remaining = remaining;
        Ok(reference)
    }
}

#[cfg(all(test, unix))]
mod open_workspace_tests;
#[cfg(all(test, unix))]
mod tests;
