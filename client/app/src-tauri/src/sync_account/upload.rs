use std::{
    collections::HashMap,
    fs::File,
    io::{self, BufReader, Read, Seek, Write},
    num::NonZeroU64,
    path::Path,
};

use sha2::{Digest as _, Sha256};
#[cfg(target_os = "macos")]
use situate_core::content::GitPackExtension;
use situate_core::{
    ai_storage::Storage,
    content::{ContentError, ContentStore, GitHistorySelection, portable_drafts},
    sync_git_snapshot::{CapturedGitHistory, GitHistoryRoots},
    sync_pack::LocalPack,
    sync_portable_conversations, sync_portable_inventory, sync_portable_plugins,
};
use situate_sync_protocol::{
    Digest, Error as ProtocolError, Head, Id, MAX_PAYLOAD_REFS, ParsedUnit, Scope, SealedUnit,
    UnitPosition, UnitRef,
    assembly::compress_segment,
    manifest::{Chunk, Export, Manifest, ManifestError, Payload, RetainedRoot, Segment},
    seal,
};
use zeroize::{Zeroize, Zeroizing};

#[cfg(target_os = "macos")]
use super::portable::MAX_GIT_PACKS;
use super::portable::{
    CONVERSATION_STREAM_VERSION, CONVERSATIONS, EXPORT_BYTE_LIMITS, FILE_DRAFTS, MAX_STAGED_BYTES,
    PACK_LIMITS, PLUGINS, SINGLETON_EXPORT_ID, WORKSPACE_HEADER, manifest_policy, staging_dir,
};

#[cfg(target_os = "macos")]
mod cache;
pub(crate) mod publication;
mod segments;

#[derive(Default)]
pub(in crate::sync_account) struct CaptureBasis {
    history: situate_core::content::GitHistoryBasis,
    pub(in crate::sync_account) recorded: bool,
    #[cfg(target_os = "macos")]
    owners: Option<cache::Cached>,
    #[cfg(target_os = "macos")]
    pub(in crate::sync_account) git_chats: bool,
    #[cfg(all(test, target_os = "macos"))]
    exports: [usize; 2],
}

const CHUNK_BYTES: u64 = 4 * 1024 * 1024;

#[derive(Debug)]
pub(crate) enum PrepareError {
    Storage(io::Error),
    Protocol(ProtocolError),
    Manifest(ManifestError),
    Content(ContentError),
    Migration(situate_migrations::MigrationError),
    Session(String),
    SourceBusy,
    SourceChanged,
    Capacity,
    ProcessingLimit,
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
    #[cfg(target_os = "macos")]
    trees: Option<(
        sync_portable_conversations::ChatSnapshot,
        sync_portable_conversations::ChatTrees,
    )>,
    pub(super) file: Option<File>,
    pub(crate) digest: Digest,
}

impl ConversationExport {
    fn capture_limit(_staging: &Path) -> Result<u64, PrepareError> {
        #[cfg(all(target_os = "macos", feature = "native-smoke"))]
        use crate::native_smoke::sync::{QuotaCaptureFault, quota_capture_fault};
        #[cfg(all(target_os = "macos", feature = "native-smoke"))]
        let fault = quota_capture_fault(_staging);
        #[cfg(all(target_os = "macos", feature = "native-smoke"))]
        if matches!(fault, Some(QuotaCaptureFault::StorageFull)) {
            return Err(io::Error::from_raw_os_error(libc::ENOSPC).into());
        }
        let byte_limit = MAX_STAGED_BYTES;
        #[cfg(all(target_os = "macos", feature = "native-smoke"))]
        let byte_limit = if matches!(fault, Some(QuotaCaptureFault::SnapshotLimit)) {
            1
        } else {
            byte_limit
        };
        Ok(byte_limit)
    }

    fn capture(storage: &Storage, staging: &Path) -> Result<Self, PrepareError> {
        let byte_limit = Self::capture_limit(staging)?;
        let mut file = tempfile::tempfile_in(staging)?;
        let digest = stream_conversations(storage, &mut file, byte_limit)?;
        Ok(Self {
            file: Some(file),
            digest,
            #[cfg(target_os = "macos")]
            trees: None,
        })
    }

    #[cfg(target_os = "macos")]
    pub(super) fn snapshot(&self) -> Option<&sync_portable_conversations::ChatSnapshot> {
        self.trees.as_ref().map(|(snapshot, _)| snapshot)
    }

    fn matches(&self, storage: &Storage) -> Result<bool, PrepareError> {
        #[cfg(target_os = "macos")]
        if let Some((_, cache)) = &self.trees {
            let snapshot = if self.file.is_none() {
                cache.known_snapshot(storage, MAX_STAGED_BYTES)?
            } else {
                cache.snapshot(storage, MAX_STAGED_BYTES)?
            };
            return Ok(snapshot.digest() == self.digest);
        }
        Ok(stream_conversations(storage, io::sink(), MAX_STAGED_BYTES)? == self.digest)
    }

    #[cfg(target_os = "macos")]
    pub(super) fn stream_digest(&self) -> io::Result<Digest> {
        if self.file.is_some() {
            return Ok(self.digest);
        }
        self.snapshot()
            .ok_or(io::ErrorKind::InvalidData)?
            .stream_digest()
    }

    pub(crate) fn stage(
        &self,
        private_staging: &Path,
    ) -> io::Result<sync_portable_conversations::StagedConversations> {
        #[cfg(target_os = "macos")]
        if self.file.is_none()
            && let Some(snapshot) = self.snapshot()
        {
            let mut file = tempfile::tempfile_in(private_staging)?;
            snapshot.write_stream(&mut file)?;
            file.rewind()?;
            return sync_portable_conversations::reconstruct_stream(
                file,
                private_staging,
                MAX_STAGED_BYTES,
            );
        }
        let mut file = self.file.as_ref().ok_or(io::ErrorKind::InvalidData)?;
        file.rewind()?;
        sync_portable_conversations::reconstruct_stream(file, private_staging, MAX_STAGED_BYTES)
    }

    #[cfg(test)]
    pub(crate) fn empty_fixture() -> Self {
        let bytes = b"SITUCNV2\0E";
        let mut file = tempfile::tempfile().unwrap();
        file.write_all(bytes).unwrap();
        Self {
            file: Some(file),
            digest: Sha256::digest(bytes).into(),
            #[cfg(target_os = "macos")]
            trees: None,
        }
    }
}

fn stream_conversations(
    storage: &Storage,
    out: impl Write,
    byte_limit: u64,
) -> Result<Digest, PrepareError> {
    let mut hash = ring::digest::Context::new(&ring::digest::SHA256);
    let out = HashWriter {
        out,
        hash: &mut hash,
    };
    sync_portable_conversations::capture_stream(storage, out, byte_limit)
        .map_err(conversation_error)?;
    Ok(hash.finish().as_ref().try_into().expect("SHA-256 digest"))
}

fn conversation_error(error: io::Error) -> PrepareError {
    if sync_portable_conversations::is_stream_limit_error(&error) {
        PrepareError::Capacity
    } else {
        error.into()
    }
}

struct HashWriter<'a, W> {
    out: W,
    hash: &'a mut ring::digest::Context,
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
    #[cfg(target_os = "macos")]
    pub(super) fn from_git(
        history: &situate_core::sync_git_snapshot::workspace::WorkspaceHistory,
        staging: &Path,
        git_chats: bool,
    ) -> Result<Self, ContentError> {
        if git_chats {
            let records = history.read_other_records()?;
            return Ok(Self {
                header: records.settings,
                conversations: ConversationExport {
                    trees: None,
                    file: None,
                    digest: history.chat_fingerprint(MAX_STAGED_BYTES)?,
                },
                plugins: records.plugins,
                file_drafts: records.drafts,
            });
        }
        let mut file = tempfile::tempfile_in(staging)?;
        let mut hash = ring::digest::Context::new(&ring::digest::SHA256);
        let out = HashWriter {
            out: &mut file,
            hash: &mut hash,
        };
        let records = history.read_records(out, MAX_STAGED_BYTES)?;
        Ok(Self {
            header: records.settings,
            conversations: ConversationExport {
                trees: None,
                file: Some(file),
                digest: hash.finish().as_ref().try_into().expect("SHA-256"),
            },
            plugins: records.plugins,
            file_drafts: records.drafts,
        })
    }

    pub(in crate::sync_account) fn digests(&self) -> [Digest; 4] {
        [
            Sha256::digest(&self.header).into(),
            self.conversations.digest,
            Sha256::digest(&self.plugins).into(),
            Sha256::digest(&self.file_drafts).into(),
        ]
    }

    fn capture(source: &Path, workspace_id: &str, staging: &Path) -> Result<Self, PrepareError> {
        #[cfg(all(test, unix))]
        open_workspace_tests::before_records();
        let storage = Storage::open(source, workspace_id).map_err(io::Error::other)?;
        Ok(Self {
            header: sync_portable_inventory::capture_header(source)?,
            conversations: ConversationExport::capture(&storage, staging)?,
            plugins: sync_portable_plugins::capture_portable(source)?,
            file_drafts: portable_drafts::capture(source).map_err(PrepareError::Content)?,
        })
    }

    #[cfg(target_os = "macos")]
    pub(super) fn matches_confirmed(
        source: &Path,
        workspace_id: &str,
        expected: &situate_core::sync_reconciliation::OwnerStates,
        trees: Option<&sync_portable_conversations::ChatTrees>,
    ) -> Result<bool, PrepareError> {
        let digest = |bytes: Vec<u8>| Digest::from(Sha256::digest(&bytes));
        if sync_portable_inventory::header_digests(&sync_portable_inventory::capture_header(
            source,
        )?) != (expected.header, expected.reads)
            || digest(portable_drafts::capture(source).map_err(PrepareError::Content)?)
                != expected.drafts
            || digest(sync_portable_plugins::capture_portable(source)?) != expected.plugins
        {
            return Ok(false);
        }
        let storage = Storage::open(source, workspace_id).map_err(io::Error::other)?;
        let digest = match trees {
            Some(cache) => cache.git_snapshot(&storage, MAX_STAGED_BYTES)?.digest(),
            None => stream_conversations(&storage, io::sink(), MAX_STAGED_BYTES)?,
        };
        Ok(digest == expected.conversations)
    }

    fn matches(&self, source: &Path, workspace_id: &str) -> Result<bool, PrepareError> {
        let storage = Storage::open(source, workspace_id).map_err(io::Error::other)?;
        Ok(
            self.header == sync_portable_inventory::capture_header(source)?
                && self.conversations.matches(&storage)?
                && self.plugins == sync_portable_plugins::capture_portable(source)?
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
    #[cfg(target_os = "macos")]
    pub(super) stamp: crate::workspaces::SyncCaptureStamp,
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

    #[cfg(target_os = "macos")]
    pub(in crate::sync_account) fn seal_workspace(
        mut self,
        ctx: SealContext<'_>,
        data: &Path,
        available: u64,
        base: Option<(&Manifest, &super::reconstruct::git::GitWorkspace)>,
    ) -> Result<PreparedRevision, PrepareError> {
        use situate_core::sync_git_snapshot::workspace;
        let files_only =
            base.filter(|(_, git)| self.snapshot.records.digests() == git.records.digests());
        let base = base.map(|(manifest, git)| (manifest, &git.history));
        if ctx.parent != base.map(|(manifest, _)| manifest.revision)
            || base.is_some_and(|(manifest, history)| {
                manifest.active != history.target().as_bytes() || !manifest.exports.is_empty()
            })
        {
            return Err(PrepareError::SourceChanged);
        }
        let limit = available.min(MAX_STAGED_BYTES);
        let owners = super::setup::exchange::fingerprint::records(
            &self.snapshot.records,
            self.snapshot.git.roots(),
        );
        let records = &mut self.snapshot.records;
        let mut capture = |repack| {
            if let Some((_, git)) = files_only {
                workspace::capture_files(&self.snapshot.git, &git.history, repack, limit)
            } else if let Some(trees) = records.conversations.snapshot() {
                if trees.digest() != records.conversations.digest
                    || (records.conversations.file.is_some()
                        && !records.conversations.verify_into(io::sink())?)
                {
                    return Err(PrepareError::SourceChanged);
                }
                workspace::capture_chats(
                    &self.snapshot.git,
                    workspace::Records {
                        settings: &records.header,
                        conversations: trees,
                        conversation_limit: MAX_STAGED_BYTES,
                        plugins: &records.plugins,
                        drafts: &records.file_drafts,
                    },
                    base.map(|(_, history)| history),
                    repack,
                    limit,
                )
            } else {
                let stream = records
                    .conversations
                    .file
                    .as_mut()
                    .ok_or(PrepareError::SourceChanged)?;
                stream.rewind()?;
                workspace::capture(
                    &self.snapshot.git,
                    workspace::Records {
                        settings: &records.header,
                        conversations: stream,
                        conversation_limit: MAX_STAGED_BYTES,
                        plugins: &records.plugins,
                        drafts: &records.file_drafts,
                    },
                    base.map(|(_, history)| history),
                    repack,
                    limit,
                )
            }
            .map_err(|error| match error {
                ContentError::Io(e) if e.kind() == io::ErrorKind::FileTooLarge => {
                    PrepareError::ProcessingLimit
                }
                other => PrepareError::Content(other),
            })
        };
        let mut packs = base.map(|(m, _)| m.packs.clone()).unwrap_or_default();
        let mut repack = packs.len() >= MAX_PAYLOAD_REFS;
        let mut git = loop {
            let mut candidate = capture(repack)?;
            if repack {
                packs.clear();
            }
            if workspace_payloads_fit(&packs, &mut candidate.packs, limit)? {
                break candidate;
            }
            if repack || packs.is_empty() {
                return Err(PrepareError::ProcessingLimit);
            }
            repack = true;
        };
        let mut output = Output {
            ctx,
            remaining: limit,
            dir: staging_dir(data, ".sync-upload-")?,
            units: Vec::new(),
        };
        for pack in &mut git.packs {
            packs.push(output.seal_payload(pack, PACK_LIMITS.pack_bytes)?);
        }
        finish_inventory(
            output,
            git.roots,
            packs,
            vec![],
            limit,
            Some((base.map(|(m, _)| m.active), owners)),
        )
    }

    #[cfg(target_os = "macos")]
    pub(in crate::sync_account) fn seal_after(
        self,
        ctx: SealContext<'_>,
        data: &Path,
        previous: &Manifest,
    ) -> Result<PreparedRevision, PrepareError> {
        if ctx.parent != Some(previous.revision) {
            return Err(PrepareError::SourceChanged);
        }
        let git = RevisionGit::after(&self.snapshot.git, previous)?;
        let prepared = seal_inventory(
            ctx,
            git,
            self.snapshot.records,
            data,
            MAX_STAGED_BYTES,
            Some(previous),
        )?;
        drop(self.staging);
        Ok(prepared)
    }
}

struct RevisionGit {
    roots: GitHistoryRoots,
    retained: Vec<Payload>,
    fresh: Option<LocalPack>,
}

impl From<CapturedGitHistory> for RevisionGit {
    fn from(git: CapturedGitHistory) -> Self {
        Self {
            roots: git.roots,
            retained: Vec::new(),
            fresh: Some(git.pack),
        }
    }
}

#[cfg(target_os = "macos")]
impl RevisionGit {
    fn after(git: &GitHistorySelection, previous: &Manifest) -> Result<Self, PrepareError> {
        let roots = GitHistoryRoots::from_manifest(
            previous.active,
            previous
                .retained
                .iter()
                .map(|root| (root.name.clone(), root.commit)),
        )
        .map_err(PrepareError::Content)?;
        let extension = if git.roots() == &roots {
            GitPackExtension::SameObjects
        } else if previous.packs.len() < MAX_GIT_PACKS {
            git.export_after(&roots, PACK_LIMITS.pack_bytes)
                .map_err(PrepareError::Content)?
        } else {
            GitPackExtension::NeedsFullPack
        };
        let fresh = match extension {
            GitPackExtension::SameObjects => None,
            GitPackExtension::AddedObjects(mut pack) => {
                let size = pack.seek(io::SeekFrom::End(0))?;
                let base_size: u64 = previous.packs.iter().map(|p| p.byte_length).sum();
                if size.saturating_add(base_size) > PACK_LIMITS.pack_bytes {
                    return Ok(git
                        .export(PACK_LIMITS.pack_bytes)
                        .map_err(PrepareError::Content)?
                        .into());
                }
                pack.rewind()?;
                Some(pack)
            }
            GitPackExtension::NeedsFullPack => {
                return Ok(git
                    .export(PACK_LIMITS.pack_bytes)
                    .map_err(PrepareError::Content)?
                    .into());
            }
        };
        Ok(Self {
            roots: git.roots().clone(),
            retained: previous.packs.clone(),
            fresh,
        })
    }
}

#[cfg(target_os = "macos")]
fn workspace_payloads_fit(
    prior: &[Payload],
    added: &mut [LocalPack],
    limit: u64,
) -> io::Result<bool> {
    // Every nonempty range consumes at least one signed unit. Count actual
    // chunks below; the legacy aggregate pack count applies only to exports.
    let mut bytes: u64 = prior.iter().map(|p| p.byte_length).sum();
    let mut units: usize = prior.iter().map(|p| p.chunks.len()).sum();
    for pack in added {
        let size = pack.seek(io::SeekFrom::End(0))?;
        pack.rewind()?;
        bytes = bytes.saturating_add(size);
        units += size.div_ceil(CHUNK_BYTES) as usize;
    }
    Ok(bytes <= limit && units <= MAX_PAYLOAD_REFS)
}

impl OpenWorkspaceCapture {
    #[cfg(test)]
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
    let root = authorization.sync_capture_root()?;
    match root.join(".situate/history.git").symlink_metadata() {
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            workspaces.with_sync_capture(window, authorization, &quit_pending, |_, _, _| Ok(()))?;
        }
        Err(error) => return Err(error.into()),
    }
    let capture = capture_for_setup(
        || capture_open_workspace(workspaces, window, authorization, &quit_pending, data),
        std::thread::sleep,
    )?;
    #[cfg(target_os = "macos")]
    let prepared = capture.seal_workspace(ctx, data, available_ciphertext_bytes, None)?;
    #[cfg(not(target_os = "macos"))]
    let prepared = capture.seal(ctx, data, available_ciphertext_bytes)?;
    workspaces
        .with_authorized_control(window, authorization, quit_pending, || {
            authorization.check_sync_capture_open()?;
            Ok(prepared)
        })
        .map_err(PrepareError::Session)
}

// Initial setup has no background poll yet. Retry only the local read, before
// sealing a revision, without holding the editor's operation lock.
fn capture_for_setup(
    mut capture: impl FnMut() -> Result<WorkspaceCapture, PrepareError>,
    mut wait: impl FnMut(std::time::Duration),
) -> Result<WorkspaceCapture, PrepareError> {
    for delay in [50, 150, 550] {
        match capture() {
            Err(PrepareError::SourceBusy) => wait(std::time::Duration::from_millis(delay)),
            result => return result,
        }
    }
    capture()
}

pub(in crate::sync_account) fn capture_open_workspace(
    workspaces: &crate::workspaces::Workspaces,
    window: &str,
    authorization: &crate::workspaces::AuthorizationSession,
    quit_pending: impl Fn() -> bool,
    data: &Path,
) -> Result<WorkspaceCapture, PrepareError> {
    capture_with_history(
        workspaces,
        window,
        authorization,
        quit_pending,
        data,
        &mut CaptureBasis::default(),
    )
}

pub(in crate::sync_account) fn capture_with_history(
    workspaces: &crate::workspaces::Workspaces,
    window: &str,
    authorization: &crate::workspaces::AuthorizationSession,
    quit_pending: impl Fn() -> bool,
    data: &Path,
    basis: &mut CaptureBasis,
) -> Result<WorkspaceCapture, PrepareError> {
    let staging = staging_dir(data, ".sync-capture-")?;
    let stamp = workspaces.checkpoint_stamp(window, authorization, &quit_pending)?;
    #[cfg(all(target_os = "macos", feature = "native-smoke"))]
    let confirm_polls = crate::native_smoke::sync::pause_for_capture_polls();
    let source = authorization.sync_capture_root()?;
    let workspace_id = authorization.workspace_id();
    #[cfg(target_os = "macos")]
    let mut next_owners = None;
    let snapshot = (|| {
        let reader = situate_core::content::GitHistoryReader::open(&source)
            .map_err(PrepareError::Content)?;
        sync_portable_inventory::validate_workspace_inventory(&source)?;
        let git = if basis.recorded {
            reader.select_recorded_history_with_basis(staging.path(), &mut basis.history)
        } else {
            reader.select_git_history_with_basis(staging.path(), &mut basis.history)
        }
        .map_err(PrepareError::Content)?;
        if !stamp.files.pending_paths.is_empty() {
            let drafts = situate_core::content::read_recovery_drafts(&source)
                .map_err(PrepareError::Content)?;
            if stamp
                .files
                .pending_paths
                .iter()
                .any(|path| !drafts.iter().any(|draft| &draft.path == path))
            {
                return Err(PrepareError::SourceBusy);
            }
        }
        #[cfg(target_os = "macos")]
        let (git, records) = {
            let mut git = git;
            let (records, candidate) = basis.records(
                &mut git,
                &source,
                workspace_id,
                staging.path(),
                authorization.chat_trees(),
            )?;
            next_owners = candidate;
            (git, records)
        };
        #[cfg(not(target_os = "macos"))]
        let records = {
            let records = WorkspaceRecords::capture(&source, workspace_id, staging.path())?;
            sync_portable_inventory::validate_workspace_inventory(&source)?;
            if !records.matches(&source, workspace_id)? {
                return Err(PrepareError::SourceChanged);
            }
            records
        };
        if !reader
            .git_selection_is_current(&git)
            .map_err(PrepareError::Content)?
        {
            return Err(PrepareError::SourceChanged);
        }
        Ok(OpenWorkspaceCapture { git, records })
    })();
    if authorization.sync_capture_root()? != source {
        return Err(PrepareError::SourceChanged);
    }
    let current = workspaces.checkpoint_stamp(window, authorization, quit_pending)?;
    if current.files != stamp.files {
        return Err(PrepareError::SourceChanged);
    }
    let snapshot = snapshot?;
    // A competing operation may finish without changing portable bytes. Drop
    // this capture and start over under the new generation, before sealing.
    if current != stamp {
        return Err(PrepareError::SourceBusy);
    }
    #[cfg(target_os = "macos")]
    {
        basis.owners = next_owners;
    }
    #[cfg(all(target_os = "macos", feature = "native-smoke"))]
    if confirm_polls {
        crate::native_smoke::sync::complete_capture_polls();
    }
    Ok(WorkspaceCapture {
        snapshot,
        staging,
        #[cfg(target_os = "macos")]
        stamp,
    })
}

pub(crate) fn seal_revision(
    ctx: SealContext<'_>,
    git: CapturedGitHistory,
    records: WorkspaceRecords,
    data: &Path,
    available_ciphertext_bytes: u64,
) -> Result<PreparedRevision, PrepareError> {
    seal_inventory(
        ctx,
        git.into(),
        records,
        data,
        available_ciphertext_bytes,
        None,
    )
}

fn seal_inventory(
    ctx: SealContext<'_>,
    git: RevisionGit,
    records: WorkspaceRecords,
    data: &Path,
    available_ciphertext_bytes: u64,
    previous: Option<&Manifest>,
) -> Result<PreparedRevision, PrepareError> {
    let mut output = Output {
        ctx,
        remaining: available_ciphertext_bytes.min(MAX_STAGED_BYTES),
        dir: staging_dir(data, ".sync-upload-")?,
        units: Vec::new(),
    };
    let mut packs = git.retained;
    if let Some(mut pack) = git.fresh {
        packs.push(output.seal_payload(&mut pack, PACK_LIMITS.pack_bytes)?);
    }
    let WorkspaceRecords {
        header,
        conversations,
        plugins,
        file_drafts,
    } = records;
    let header = output.seal_bundle(WORKSPACE_HEADER, header, EXPORT_BYTE_LIMITS[0], previous)?;
    let payload = if let Some(export) = matching_export(
        previous,
        CONVERSATIONS,
        CONVERSATION_STREAM_VERSION,
        conversations.digest,
    ) {
        export.payload.clone()
    } else {
        let mut stream = conversations.file.ok_or(PrepareError::SourceChanged)?;
        stream.rewind()?;
        let prior = previous.and_then(|manifest| {
            manifest.exports.iter().find(|export| {
                (export.format, export.version, export.id)
                    == (
                        CONVERSATIONS,
                        CONVERSATION_STREAM_VERSION,
                        SINGLETON_EXPORT_ID,
                    )
            })
        });
        let payload = output.seal_conversations(stream, prior)?;
        if payload.digest != conversations.digest {
            return Err(PrepareError::SourceChanged);
        }
        payload
    };
    let conversations = Export {
        format: CONVERSATIONS,
        version: CONVERSATION_STREAM_VERSION,
        id: SINGLETON_EXPORT_ID,
        payload,
    };
    let plugins = output.seal_bundle(PLUGINS, plugins, EXPORT_BYTE_LIMITS[2], previous)?;
    let drafts = output.seal_bundle(FILE_DRAFTS, file_drafts, EXPORT_BYTE_LIMITS[3], previous)?;
    let exports = vec![header, conversations, plugins, drafts];
    finish_inventory(
        output,
        git.roots,
        packs,
        exports,
        available_ciphertext_bytes,
        None,
    )
}

type WorkspaceBinding = (
    Option<[u8; 20]>,
    situate_core::sync_reconciliation::OwnerStates,
);

fn finish_inventory(
    mut output: Output<'_>,
    roots: GitHistoryRoots,
    packs: Vec<Payload>,
    exports: Vec<Export>,
    available_ciphertext_bytes: u64,
    workspace: Option<WorkspaceBinding>,
) -> Result<PreparedRevision, PrepareError> {
    let manifest = Manifest {
        revision: output.ctx.revision,
        parent: output.ctx.parent,
        active: roots
            .active
            .as_bytes()
            .try_into()
            .expect("Git SHA-1 object ID"),
        retained: roots
            .retained
            .into_iter()
            .map(|(name, oid)| RetainedRoot {
                name,
                commit: oid.as_bytes().try_into().expect("Git SHA-1 object ID"),
            })
            .collect(),
        packs,
        exports,
    };
    let policy = manifest_policy(available_ciphertext_bytes.min(MAX_STAGED_BYTES));
    let plaintext = Zeroizing::new(manifest.encode(&policy).map_err(PrepareError::Manifest)?);
    let mut references: Vec<_> = manifest
        .packs
        .iter()
        .chain(manifest.exports.iter().map(|export| &export.payload))
        .flat_map(|payload| payload.chunks.iter().map(|chunk| chunk.unit))
        .collect();
    references.sort_unstable_by_key(|reference| reference.id);
    let manifest_ref = output.seal_unit(UnitPosition::Manifest, &plaintext)?;
    let mut head = Head::new(output.ctx.revision, manifest_ref, references)?;
    if let Some((base, _)) = workspace {
        head = head.with_git_range(base, manifest.active)?;
    }
    Ok(PreparedRevision {
        head,
        #[cfg(target_os = "macos")]
        owner_states: match workspace {
            Some((_, owners)) => owners,
            None => super::setup::exchange::fingerprint::manifest(&manifest)?,
        },
        units: output.units,
        scope: output.ctx.scope,
        epoch: output.ctx.epoch,
        parent: output.ctx.parent,
        _staging: output.dir,
    })
}

fn matching_export(
    previous: Option<&Manifest>,
    format: u64,
    version: u64,
    digest: Digest,
) -> Option<&Export> {
    previous?.exports.iter().find(|export| {
        (
            export.format,
            export.version,
            export.id,
            export.payload.digest,
        ) == (format, version, SINGLETON_EXPORT_ID, digest)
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
        previous: Option<&Manifest>,
    ) -> Result<Export, PrepareError> {
        let bytes = Zeroizing::new(bytes);
        if let Some(export) = matching_export(previous, format, 1, Sha256::digest(&*bytes).into()) {
            return Ok(export.clone());
        }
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
                segment: None,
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

    fn seal_conversations(
        &mut self,
        source: File,
        previous: Option<&Export>,
    ) -> Result<Payload, PrepareError> {
        let mut input = BufReader::with_capacity(64 * 1024, source);
        let mut reusable: HashMap<(Digest, usize), Vec<Chunk>> = HashMap::new();
        for chunk in previous
            .into_iter()
            .flat_map(|export| export.payload.chunks.iter().rev())
        {
            if let Some(segment) = chunk.segment {
                reusable
                    .entry((segment.digest, segment.byte_length))
                    .or_default()
                    .push(*chunk);
            }
        }
        let mut bytes = Zeroizing::new(Vec::new());
        let mut digest = Sha256::new();
        let mut byte_length = 0;
        let mut chunks = Vec::new();
        loop {
            bytes.zeroize();
            segments::read_segment(&mut input, &mut bytes)?;
            if bytes.is_empty() {
                break;
            }
            byte_length += bytes.len() as u64;
            if byte_length > MAX_STAGED_BYTES || chunks.len() == MAX_PAYLOAD_REFS {
                return Err(PrepareError::Capacity);
            }
            digest.update(&*bytes);
            let segment_digest = Sha256::digest(&*bytes).into();
            if let Some(chunk) = reusable
                .get_mut(&(segment_digest, bytes.len()))
                .and_then(Vec::pop)
            {
                chunks.push(chunk);
                continue;
            }
            let position = chunks.len() as u64;
            let compressed = compress_segment(&bytes)?;
            let deflated = compressed.len() < bytes.len();
            let body = if deflated { &compressed } else { &bytes };
            let unit = self.seal_unit(UnitPosition::Payload(position), body)?;
            chunks.push(Chunk {
                origin: self.ctx.revision,
                unit,
                segment: Some(Segment {
                    position,
                    byte_length: bytes.len(),
                    digest: segment_digest,
                    deflated,
                }),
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
