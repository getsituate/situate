use std::{
    io,
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};

use ring::rand::{SecureRandom, SystemRandom};

use situate_core::sync_pin::Pin;
use situate_sync_protocol::{
    AuthenticatedPack, DownloadLease, DownloadLeaseRequest, LogPin, Scope, VerifiedLog,
    VerifiedManifestHead,
    assembly::{AssembledPayload, AssemblyError, AuthenticatedInventory},
    manifest::{Manifest, ManifestError},
};

#[cfg(test)]
use super::{
    client::Vault,
    recovery::{RecoveryTarget, load_verified_member},
};
use super::{
    portable::{MAX_STAGED_BYTES, fits_pack_limits, manifest_policy, staging_dir},
    records::{RecordError, Records},
    recovery::RecoveryError,
};

#[cfg(any(target_vendor = "apple", windows))]
mod cache;

#[derive(Debug)]
pub(crate) enum DownloadError {
    RevisionChanged,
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
    #[cfg(any(target_vendor = "apple", windows))]
    pub(super) pin: Pin,
    #[cfg(any(target_vendor = "apple", windows))]
    pub(super) head: situate_sync_protocol::Head,
    #[cfg(any(target_vendor = "apple", windows))]
    pub(super) git_targets: Vec<[u8; 20]>,
    pub(super) manifest: Manifest,
    pub(super) packs: Vec<AuthenticatedPack>,
    pub(super) _staging: Arc<tempfile::TempDir>,
    #[cfg(any(target_vendor = "apple", windows))]
    pub(super) lease: Option<DownloadLease>,
}

struct Protection {
    lease: DownloadLease,
    renewed: Instant,
}

impl Protection {
    async fn acquire(
        records: &Records<'_>,
        scope: Scope,
        revision: [u8; 32],
    ) -> Result<Self, DownloadError> {
        let mut id = [0; 32];
        SystemRandom::new().fill(&mut id).map_err(|_| {
            DownloadError::Staging(io::Error::other("Synchronization identifier unavailable"))
        })?;
        let lease = DownloadLease {
            scope,
            id,
            revision,
        };
        let renewed = Self::protect(records, lease).await?;
        Ok(Self { lease, renewed })
    }

    async fn renew(&mut self, records: &Records<'_>) -> Result<(), DownloadError> {
        if self.renewed.elapsed() >= Duration::from_secs(60) {
            self.renewed = Self::protect(records, self.lease).await?;
        }
        Ok(())
    }

    async fn protect(
        records: &Records<'_>,
        lease: DownloadLease,
    ) -> Result<Instant, DownloadError> {
        let started = Instant::now();
        match records
            .download_lease(DownloadLeaseRequest::Protect(lease))
            .await
        {
            Ok(()) => Ok(started),
            Err(RecordError::Rejected(reqwest::StatusCode::CONFLICT)) => {
                Err(DownloadError::RevisionChanged)
            }
            Err(error) => Err(error.into()),
        }
    }
}

#[cfg(any(target_vendor = "apple", windows))]
pub(super) async fn release(records: &Records<'_>, lease: Option<DownloadLease>) {
    if let Some(lease) = lease {
        let _ = tokio::time::timeout(
            Duration::from_secs(2),
            records.download_lease(DownloadLeaseRequest::Release(lease)),
        )
        .await;
    }
}

#[cfg(test)]
pub(super) async fn stage_member_revision(
    records: Records<'_>,
    key_vault: Arc<dyn Vault>,
    data: &Path,
    target: RecoveryTarget,
    max_staged_bytes: u64,
) -> Result<StagedRevision, DownloadError> {
    stage_member_revision_with_progress(records, key_vault, data, target, max_staged_bytes, |_| {})
        .await
}

#[cfg(test)]
pub(super) async fn stage_member_revision_with_progress(
    records: Records<'_>,
    key_vault: Arc<dyn Vault>,
    data: &Path,
    target: RecoveryTarget,
    max_staged_bytes: u64,
    report: impl FnMut(u8) + Send,
) -> Result<StagedRevision, DownloadError> {
    let records = records.select_owner(target.scope, target.device).await?;
    let (log, key, pin) = load_verified_member(&records, key_vault, data, target).await?;
    stage_verified_revision(
        &records,
        data,
        &log,
        pin,
        &key.content_key,
        max_staged_bytes,
        report,
    )
    .await
}

pub(super) async fn stage_verified_revision(
    records: &Records<'_>,
    data: &Path,
    log: &VerifiedLog,
    pin: Pin,
    key: &[u8; 32],
    max_staged_bytes: u64,
    mut report: impl FnMut(u8) + Send,
) -> Result<StagedRevision, DownloadError> {
    let context = log.manifest_head().ok_or(RecoveryError::Unconfirmed)?;
    let bytes = read_manifest_unit(records, log).await?;
    let inventory = open_inventory(&context, key, &bytes, max_staged_bytes)?;
    let total = inventory
        .manifest()
        .packs
        .iter()
        .flat_map(|pack| &pack.chunks)
        .map(|chunk| chunk.unit.byte_length() as u64)
        .sum();
    let mut progress = DownloadProgress::default();
    report(0);
    let staged = stage_inventory(
        records,
        data,
        log,
        pin,
        &inventory,
        DownloadPurpose::NewFolder { max_staged_bytes },
        &mut |bytes| {
            if let Some(percent) = progress.advance(bytes, total) {
                report(percent);
            }
        },
    )
    .await?;
    report(100);
    Ok(staged)
}

#[derive(Default)]
struct DownloadProgress {
    received: u64,
    percent: u8,
}

impl DownloadProgress {
    fn advance(&mut self, bytes: usize, total: u64) -> Option<u8> {
        self.received += bytes as u64;
        let percent = (self.received * 100 / total) as u8;
        if percent == self.percent || percent == 100 {
            return None;
        }
        self.percent = percent;
        Some(percent)
    }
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
    if !fits_pack_limits(inventory.manifest()) {
        return Err(AssemblyError::StagingLimit.into());
    }
    Ok(inventory)
}

#[derive(Clone, Copy)]
pub(super) enum DownloadPurpose {
    NewFolder {
        max_staged_bytes: u64,
    },
    #[cfg(any(target_vendor = "apple", windows))]
    Exchange,
}

struct DownloadStage {
    protection: Protection,
    budget: u64,
    staging: Arc<tempfile::TempDir>,
    #[cfg(any(target_vendor = "apple", windows))]
    cache: Option<Arc<cache::UnitCache>>,
    #[cfg(any(target_vendor = "apple", windows))]
    purpose: DownloadPurpose,
}

impl DownloadStage {
    async fn open(
        records: &Records<'_>,
        data: &Path,
        log: &VerifiedLog,
        inventory: &AuthenticatedInventory<'_>,
        purpose: DownloadPurpose,
    ) -> Result<Self, DownloadError> {
        let protection =
            Protection::acquire(records, *log.scope(), inventory.manifest().revision).await?;
        let data = data.to_owned();
        #[cfg(any(target_vendor = "apple", windows))]
        let cache = {
            let data = data.clone();
            records
                .prepare_selected(move || cache::UnitCache::open(&data).ok().map(Arc::new))
                .await?
        };
        let staging = Arc::new(
            records
                .prepare_selected(move || staging_dir(&data, ".sync-download-"))
                .await?
                .map_err(DownloadError::Staging)?,
        );
        Ok(Self {
            protection,
            budget: match purpose {
                DownloadPurpose::NewFolder { max_staged_bytes } => {
                    max_staged_bytes.min(MAX_STAGED_BYTES)
                }
                #[cfg(any(target_vendor = "apple", windows))]
                DownloadPurpose::Exchange => MAX_STAGED_BYTES,
            },
            #[cfg(any(target_vendor = "apple", windows))]
            purpose,
            staging,
            #[cfg(any(target_vendor = "apple", windows))]
            cache,
        })
    }

    async fn packs(
        &mut self,
        records: &Records<'_>,
        log: &VerifiedLog,
        inventory: &AuthenticatedInventory<'_>,
        start: usize,
        advance: &mut (dyn FnMut(usize) + Send),
    ) -> Result<Vec<AuthenticatedPack>, DownloadError> {
        let mut packs = Vec::new();
        for (index, pack) in inventory.manifest().packs.iter().enumerate().skip(start) {
            let plan = inventory.plan(index, self.budget)?;
            let payload = assemble(records, log, self, plan, advance).await?;
            self.budget -= pack.byte_length;
            packs.push(inventory.open_assembled_pack(index, payload)?);
        }
        Ok(packs)
    }
}

#[cfg(any(target_vendor = "apple", windows))]
pub(super) async fn stage_git_packs(
    records: &Records<'_>,
    data: &Path,
    log: &VerifiedLog,
    inventory: &AuthenticatedInventory<'_>,
    start: usize,
) -> Result<(Vec<AuthenticatedPack>, DownloadLease), DownloadError> {
    let mut stage =
        DownloadStage::open(records, data, log, inventory, DownloadPurpose::Exchange).await?;
    let packs = stage
        .packs(records, log, inventory, start, &mut |_| {})
        .await?;
    Ok((packs, stage.protection.lease))
}

async fn stage_inventory(
    records: &Records<'_>,
    data: &Path,
    log: &VerifiedLog,
    _pin: Pin,
    inventory: &AuthenticatedInventory<'_>,
    purpose: DownloadPurpose,
    advance: &mut (dyn FnMut(usize) + Send),
) -> Result<StagedRevision, DownloadError> {
    let manifest = inventory.manifest();
    let mut stage = DownloadStage::open(records, data, log, inventory, purpose).await?;
    let packs = stage.packs(records, log, inventory, 0, advance).await?;
    let (counter, hash) = log.tip();
    Ok(StagedRevision {
        scope: *log.scope(),
        checkpoint: LogPin { counter, hash },
        #[cfg(any(target_vendor = "apple", windows))]
        pin: _pin,
        #[cfg(any(target_vendor = "apple", windows))]
        head: log
            .head()
            .ok_or(DownloadError::IncompleteInventory)?
            .clone(),
        #[cfg(any(target_vendor = "apple", windows))]
        git_targets: log.git_targets().to_vec(),
        manifest: manifest.clone(),
        packs,
        _staging: stage.staging,
        #[cfg(any(target_vendor = "apple", windows))]
        lease: Some(stage.protection.lease),
    })
}

async fn assemble(
    records: &Records<'_>,
    log: &VerifiedLog,
    stage: &mut DownloadStage,
    plan: situate_sync_protocol::assembly::PayloadPlan,
    advance: &mut (dyn FnMut(usize) + Send),
) -> Result<AssembledPayload, DownloadError> {
    let directory = Arc::clone(&stage.staging);
    let epoch = log.record().epoch;
    #[cfg(any(target_vendor = "apple", windows))]
    let cache = stage.cache.as_ref();
    let mut assembly = records
        .prepare_selected(move || plan.begin(directory.path()))
        .await??;
    while let Some(&reference) = assembly.next_unit() {
        stage.protection.renew(records).await?;
        #[cfg(any(target_vendor = "apple", windows))]
        if let Some(cache) = cache.filter(|_| {
            matches!(stage.purpose, DownloadPurpose::NewFolder { .. })
                || assembly.next_reuses_unit()
        }) {
            let cache = cache.clone();
            if let Some(sealed) = records
                .prepare_selected(move || cache.read(epoch, reference))
                .await?
            {
                assembly = records
                    .prepare_selected(move || assembly.append(&sealed))
                    .await??;
                advance(reference.byte_length());
                continue;
            }
        }
        let sealed = records
            .read_retained_unit(*log.scope(), epoch, &reference)
            .await
            .map_err(|error| match error {
                RecordError::Rejected(reqwest::StatusCode::NOT_FOUND) => {
                    DownloadError::RevisionChanged
                }
                _ => error.into(),
            })?;
        #[cfg(any(target_vendor = "apple", windows))]
        let cache = cache.cloned();
        assembly = records
            .prepare_selected(move || {
                let joined = assembly.append(&sealed)?;
                #[cfg(any(target_vendor = "apple", windows))]
                if let Some(cache) = cache {
                    let _ = cache.remember(reference, &sealed);
                }
                Ok::<_, AssemblyError>(joined)
            })
            .await??;
        advance(reference.byte_length());
    }
    Ok(records
        .prepare_selected(move || assembly.finish())
        .await??)
}

#[cfg(test)]
mod tests {
    use super::DownloadProgress;

    #[test]
    fn download_progress_counts_bytes_and_reserves_completion_for_verified_packs() {
        let mut progress = DownloadProgress::default();
        assert_eq!(progress.advance(250, 1000), Some(25));
        assert_eq!(progress.advance(1, 1000), None);
        assert_eq!(progress.advance(748, 1000), Some(99));
        assert_eq!(progress.advance(1, 1000), None);
    }
}
