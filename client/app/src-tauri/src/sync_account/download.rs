use std::{io, path::Path, sync::Arc};

use situate_sync_protocol::{
    AuthenticatedPack, LogPin, Scope,
    assembly::{
        AssembledPayload, AssemblyError, AuthenticatedInventory, Descriptor, PayloadReader,
    },
    manifest::{Manifest, ManifestError, ManifestPolicy},
};

use super::{
    client::Vault,
    records::{RecordError, Records},
    recovery::{RecoveryError, RecoveryTarget, load_verified_member},
};

const MAX_STAGED_PLAINTEXT_BYTES: u64 = 1_000_000_000;

#[derive(Debug)]
pub(crate) enum DownloadError {
    Recovery(RecoveryError),
    Transport(RecordError),
    Manifest(ManifestError),
    Assembly(AssemblyError),
    Staging(io::Error),
}

impl From<RecoveryError> for DownloadError {
    fn from(error: RecoveryError) -> Self {
        Self::Recovery(error)
    }
}

impl From<RecordError> for DownloadError {
    fn from(error: RecordError) -> Self {
        Self::Transport(error)
    }
}

impl From<AssemblyError> for DownloadError {
    fn from(error: AssemblyError) -> Self {
        Self::Assembly(error)
    }
}

/// The exact signed revision and its privately staged, authenticated bytes, in
/// manifest order. No Git object, portable record or workspace has been opened.
pub(crate) struct StagedRevision {
    pub(crate) scope: Scope,
    pub(crate) checkpoint: LogPin,
    pub(crate) manifest: Manifest,
    pub(crate) packs: Vec<AuthenticatedPack>,
    pub(crate) exports: Vec<PayloadReader>,
    _staging: Arc<tempfile::TempDir>,
}

pub(super) async fn stage_member_revision(
    records: Records<'_>,
    key_vault: Arc<dyn Vault>,
    data: &Path,
    target: RecoveryTarget,
    policy: &ManifestPolicy<'_>,
) -> Result<StagedRevision, DownloadError> {
    let records = records.select_owner(target.scope, target.device).await?;
    let (log, key) = load_verified_member(&records, key_vault, data, target).await?;
    let context = log.manifest_head().ok_or(RecoveryError::Unconfirmed)?;
    let head = log.head().ok_or(RecoveryError::Unconfirmed)?;
    let scope = *log.scope();
    let epoch = log.record().epoch;
    let manifest = records
        .read_retained_unit(scope, epoch, head.manifest())
        .await?;
    let mut budget = policy.max_payload_bytes.min(MAX_STAGED_PLAINTEXT_BYTES);
    let policy = ManifestPolicy {
        max_payload_bytes: budget,
        ..*policy
    };
    let inventory = AuthenticatedInventory::open(&context, &key.content_key, &manifest, &policy)
        .map_err(DownloadError::Manifest)?;
    let manifest = inventory.manifest();
    let data = data.to_owned();
    let staging = Arc::new(
        records
            .prepare_selected(move || staging_dir(&data))
            .await?
            .map_err(DownloadError::Staging)?,
    );
    let mut packs = Vec::with_capacity(manifest.packs.len());
    let mut exports = Vec::with_capacity(manifest.exports.len());
    for (index, pack) in manifest.packs.iter().enumerate() {
        let plan = inventory.plan(Descriptor::Pack(index), budget)?;
        let assembled = assemble(&records, scope, epoch, &staging, plan).await?;
        packs.push(inventory.open_assembled_pack(index, assembled)?);
        budget -= pack.byte_length;
    }
    for (index, export) in manifest.exports.iter().enumerate() {
        let descriptor = Descriptor::Export(index);
        let plan = inventory.plan(descriptor, budget)?;
        let assembled = assemble(&records, scope, epoch, &staging, plan).await?;
        exports.push(inventory.open_assembled(descriptor, assembled)?);
        budget -= export.payload.byte_length;
    }
    let (counter, hash) = log.tip();
    Ok(StagedRevision {
        scope,
        checkpoint: LogPin { counter, hash },
        manifest: manifest.clone(),
        packs,
        exports,
        _staging: staging,
    })
}

async fn assemble(
    records: &Records<'_>,
    scope: Scope,
    epoch: std::num::NonZeroU64,
    staging: &Arc<tempfile::TempDir>,
    plan: situate_sync_protocol::assembly::PayloadPlan,
) -> Result<AssembledPayload, DownloadError> {
    let directory = Arc::clone(staging);
    let mut assembly = records
        .prepare_selected(move || plan.begin(directory.path()))
        .await??;
    while let Some(reference) = assembly.next_unit() {
        let sealed = records.read_retained_unit(scope, epoch, reference).await?;
        assembly = records
            .prepare_selected(move || assembly.append(&sealed))
            .await??;
    }
    Ok(records
        .prepare_selected(move || assembly.finish())
        .await??)
}

#[cfg(unix)]
fn staging_dir(data: &Path) -> io::Result<tempfile::TempDir> {
    use std::{fs, os::unix::fs::PermissionsExt};

    let parent = data.canonicalize()?;
    for ancestor in parent.ancestors() {
        match ancestor.join(".situate").symlink_metadata() {
            Ok(_) => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "Synchronization staging cannot be inside a workspace",
                ));
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    tempfile::Builder::new()
        .prefix(".sync-download-")
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir_in(parent)
}

#[cfg(not(unix))]
fn staging_dir(_data: &Path) -> io::Result<tempfile::TempDir> {
    Err(io::ErrorKind::Unsupported.into())
}
