use std::{io, path::Path, sync::Arc};

use situate_core::sync_pin::Pin;
use situate_sync_protocol::{
    AuthenticatedPack, LogPin, Scope, VerifiedLog, VerifiedManifestHead,
    assembly::{
        AssembledPayload, AssemblyError, AuthenticatedInventory, Descriptor, PayloadReader,
    },
    manifest::{Manifest, ManifestError},
};

use super::{
    client::Vault,
    portable::{
        MAX_STAGED_BYTES, fits_domain_limits, lists_every_domain, manifest_policy, staging_dir,
    },
    records::{RecordError, Records},
    recovery::{RecoveryError, RecoveryTarget, load_verified_member},
};

#[derive(Debug)]
pub(crate) enum DownloadError {
    Recovery(RecoveryError),
    Transport(RecordError),
    Manifest(ManifestError),
    IncompleteInventory,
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
    pub(super) scope: Scope,
    pub(super) checkpoint: LogPin,
    #[cfg(target_os = "macos")]
    pub(super) pin: Pin,
    #[cfg(target_os = "macos")]
    pub(super) head: situate_sync_protocol::Head,
    pub(super) manifest: Manifest,
    pub(super) packs: Vec<AuthenticatedPack>,
    pub(super) exports: Vec<PayloadReader>,
    pub(super) _staging: Arc<tempfile::TempDir>,
}

pub(super) async fn stage_member_revision(
    records: Records<'_>,
    key_vault: Arc<dyn Vault>,
    data: &Path,
    target: RecoveryTarget,
    max_staged_bytes: u64,
) -> Result<StagedRevision, DownloadError> {
    let records = records.select_owner(target.scope, target.device).await?;
    let (log, key, pin) = load_verified_member(&records, key_vault, data, target).await?;
    let context = log.manifest_head().ok_or(RecoveryError::Unconfirmed)?;
    let bytes = read_manifest_unit(&records, &log).await?;
    let inventory = open_inventory(&context, &key.content_key, &bytes, max_staged_bytes)?;
    stage_inventory(&records, data, &log, pin, &inventory, max_staged_bytes).await
}

pub(in crate::sync_account) async fn read_manifest_unit(
    records: &Records<'_>,
    log: &VerifiedLog,
) -> Result<Vec<u8>, DownloadError> {
    let head = log.head().ok_or(RecoveryError::Unconfirmed)?;
    Ok(records
        .read_retained_unit(*log.scope(), log.record().epoch, head.manifest())
        .await?)
}

pub(in crate::sync_account) fn open_inventory<'a>(
    context: &'a VerifiedManifestHead<'_>,
    key: &'a [u8; 32],
    bytes: &[u8],
    max_staged_bytes: u64,
) -> Result<AuthenticatedInventory<'a>, DownloadError> {
    let policy = manifest_policy(max_staged_bytes.min(MAX_STAGED_BYTES));
    let inventory = AuthenticatedInventory::open(context, key, bytes, &policy)
        .map_err(DownloadError::Manifest)?;
    let manifest = inventory.manifest();
    if !lists_every_domain(manifest) {
        return Err(DownloadError::IncompleteInventory);
    }
    if !fits_domain_limits(manifest) {
        return Err(AssemblyError::StagingLimit.into());
    }
    Ok(inventory)
}

pub(in crate::sync_account) async fn stage_inventory(
    records: &Records<'_>,
    data: &Path,
    log: &VerifiedLog,
    _pin: Pin,
    inventory: &AuthenticatedInventory<'_>,
    max_staged_bytes: u64,
) -> Result<StagedRevision, DownloadError> {
    let manifest = inventory.manifest();
    let scope = *log.scope();
    let epoch = log.record().epoch;
    let mut budget = max_staged_bytes.min(MAX_STAGED_BYTES);
    let data = data.to_owned();
    let staging = Arc::new(
        records
            .prepare_selected(move || staging_dir(&data, ".sync-download-"))
            .await?
            .map_err(DownloadError::Staging)?,
    );
    let mut packs = Vec::with_capacity(manifest.packs.len());
    let mut exports = Vec::with_capacity(manifest.exports.len());
    for (index, pack) in manifest.packs.iter().enumerate() {
        let plan = inventory.plan(Descriptor::Pack(index), budget)?;
        let assembled = assemble(records, scope, epoch, &staging, plan).await?;
        packs.push(inventory.open_assembled_pack(index, assembled)?);
        budget -= pack.byte_length;
    }
    for (index, export) in manifest.exports.iter().enumerate() {
        let descriptor = Descriptor::Export(index);
        let plan = inventory.plan(descriptor, budget)?;
        let assembled = assemble(records, scope, epoch, &staging, plan).await?;
        exports.push(inventory.open_assembled(descriptor, assembled)?);
        budget -= export.payload.byte_length;
    }
    let (counter, hash) = log.tip();
    Ok(StagedRevision {
        scope,
        checkpoint: LogPin { counter, hash },
        #[cfg(target_os = "macos")]
        pin: _pin,
        #[cfg(target_os = "macos")]
        head: log
            .head()
            .ok_or(DownloadError::IncompleteInventory)?
            .clone(),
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
