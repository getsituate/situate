use std::{collections::BTreeMap, io, path::Path, sync::Arc};

use ring::rand::{SecureRandom, SystemRandom};
use situate_core::{
    sync_mutation_journal::MutationJournal,
    sync_pin::{Pin, PinStore},
    sync_portable_inventory::{
        InstallError, InstalledAdmission, InstalledWorkspace, NewWorkspaceFolder,
        recover_installation, retire_unpublished_installation,
    },
};
use situate_sync_protocol::{
    AccountScope, CopyCatalogRequest, CopyCatalogRow, CopyCatalogState, CopyDeviceStatus,
    RecoveryKey, Scope, UuidV4,
};
use tauri::Manager;
use uuid::Uuid;
use zeroize::Zeroizing;

use super::{Action, Reply, Selection};
use crate::{
    sync_account::{
        Failure, Service,
        client::{RECORD_VAULT_TIMEOUT, Vault},
        download::{DownloadError, release, stage_verified_revision},
        pairing::{PairingError, PairingKeys, PairingTarget},
        portable::MAX_STAGED_BYTES,
        recipient_keys,
        reconstruct::ReconstructionError,
        records::{RecordError, Records},
        recovery::{
            RecoveryAttempt, RecoveryError, RecoveryKeys, RecoveryTarget, confirm_content_key,
            key_handoff::KEY_VAULT, load_verified_member, verify_installed_baseline,
        },
        setup::{
            binding::attach_restored,
            exchange::{Integrated, record_installed_baseline, runtime::remember_account},
        },
    },
    workspaces::{open_sync_restore, sync_restore_parent},
};

mod installation;
use installation::Download;

const UNAVAILABLE: &str = "syncRestore.unavailable";
const FAILED: &str = "syncRestore.failed";
const INTERRUPTED: &str = "syncRestore.interrupted";
const KEY_REJECTED: &str = "syncRestore.keyRejected";
const SIGN_IN_AGAIN: &str = "syncRestore.signInAgain";
const APPROVAL_CHECK_FAILED: &str = "syncRestore.approvalCheckFailed";
const PAGE_SIZE: u8 = 32;

pub(super) async fn restore(app: tauri::AppHandle, request: Action) -> Result<Reply, String> {
    let state = app.state::<Service>();
    let client = state
        .client
        .as_ref()
        .filter(|client| client.http.is_https());
    if matches!(request, Action::Availability) {
        return Ok(Reply::Availability {
            available: client.is_some(),
        });
    }
    let client = client.ok_or(UNAVAILABLE)?;
    let service = client.http.service_namespace();
    let data = app.path().app_local_data_dir().map_err(|_| FAILED)?;
    match request {
        Action::Availability => unreachable!(),
        Action::Catalog {
            email,
            after,
            account,
            device,
        } => {
            let (records, owner) = state
                .records(&data, &email)
                .map_err(|_| FAILED)?
                .select_session(service)
                .await
                .map_err(record_failure)?;
            let current = (uuid(owner.account), uuid(owner.device));
            match (account, device, after) {
                (None, None, None) => {}
                (Some(account), Some(device), _) if (account, device) == current => {}
                _ => return Err("syncRestore.accountChanged".into()),
            }
            let scope = AccountScope {
                service,
                account: owner.account,
            };
            let request =
                CopyCatalogRequest::new(scope, after.map(protocol_id).transpose()?, PAGE_SIZE)
                    .map_err(|_| FAILED)?;
            let page = records.list_copies(request).await.map_err(record_failure)?;
            let next = if page.rows.len() == usize::from(PAGE_SIZE) {
                page.rows.last().map(|row| uuid(row.copy))
            } else {
                None
            };
            let (copies, approving_devices) = project_active_copies(page.rows, owner.device);
            let devices: Vec<_> = approving_devices
                .values()
                .flatten()
                .copied()
                .collect::<std::collections::BTreeSet<_>>()
                .into_iter()
                .collect();
            let names = records.names_for(owner, &copies, &devices).await;
            Ok(Reply::Catalog {
                account: current.0,
                device: current.1,
                copies,
                approving_devices,
                names,
                next,
            })
        }
        Action::Access { email, selected } => {
            let target = target(service, selected)?;
            let records = state
                .records(&data, &email)
                .map_err(|_| FAILED)?
                .select_owner(target.scope, target.device)
                .await
                .map_err(record_failure)?;
            let download = Download::load(&records, &data, target).await?;
            let target = download.target;
            if let Some(reply) = download
                .existing(&records, &data, app.clone(), None)
                .await?
            {
                return Ok(reply);
            }
            selected_access(records, &data, target, Arc::new(KEY_VAULT), move || {
                recipient_keys::RecipientKeys::load(
                    &recipient_keys::VAULT,
                    target.scope,
                    target.device,
                    false,
                )
            })
            .await
        }
        Action::Unlock {
            email,
            selected,
            key,
        } => {
            let key = Zeroizing::new(key);
            let target = target(service, selected)?;
            let records = state
                .records(&data, &email)
                .map_err(|_| FAILED)?
                .select_owner(target.scope, target.device)
                .await
                .map_err(record_failure)?;
            let storage = data.clone();
            let progress = records
                .prepare_selected(move || local_progress(&storage, target))
                .await
                .map_err(record_failure)?
                .map_err(|_| FAILED)?;
            if progress.pending == Some(PendingAdmission::Pairing) {
                return Ok(Reply::ApprovalPending);
            }
            if progress.has_pinned_key() {
                return Err(FAILED.into());
            }
            let recovery = RecoveryKey::parse(key.trim()).map_err(|_| KEY_REJECTED)?;
            drop(key);
            let keys = tokio::time::timeout(
                RECORD_VAULT_TIMEOUT,
                records.prepare_selected(move || {
                    recipient_keys::RecipientKeys::load(
                        &recipient_keys::VAULT,
                        target.scope,
                        target.device,
                        progress.pending.is_none() && progress.pin.is_none(),
                    )
                }),
            )
            .await
            .map_err(|_| FAILED)?
            .map_err(record_failure)?
            .map_err(|_| FAILED)?;
            drop(records);
            let attempt = if progress.pending == Some(PendingAdmission::Recovery) {
                RecoveryAttempt::Retry
            } else {
                let mut operation = [0; 32];
                SystemRandom::new()
                    .fill(&mut operation)
                    .map_err(|_| FAILED)?;
                RecoveryAttempt::Begin(operation)
            };
            state
                .recover_copy(
                    &data,
                    &email,
                    RecoveryTarget {
                        returning: progress.pin.is_some(),
                        ..target
                    },
                    attempt,
                    RecoveryKeys {
                        scope: target.pin_scope(),
                        recovery: &recovery,
                        signing: &keys.signing,
                        hpke: &keys.hpke,
                    },
                )
                .await
                .map_err(recovery_failure)?;
            Ok(Reply::Access { unlocked: true })
        }
        Action::OpenExisting {
            email,
            selected,
            binding,
        } => {
            let first = target(service, selected)?;
            let records = state
                .records(&data, &email)
                .map_err(|_| FAILED)?
                .select_owner(first.scope, first.device)
                .await
                .map_err(record_failure)?;
            Download::load(&records, &data, first)
                .await?
                .existing(&records, &data, app.clone(), Some(binding))
                .await?
                .ok_or_else(|| "syncRestore.destinationChanged".into())
        }
        Action::Retire { email, selected } => {
            let target = target(service, selected)?;
            let records = state
                .records(&data, &email)
                .map_err(|_| FAILED)?
                .select_owner(target.scope, target.device)
                .await
                .map_err(record_failure)?;
            let target = Download::load(&records, &data, target).await?.target;
            records
                .prepare_selected(move || {
                    retire_unpublished_installation(&data, target.pin_scope())
                })
                .await
                .map_err(record_failure)?
                .map_err(|_| "syncRestore.couldNotChangeFolder")?;
            Ok(Reply::Retired)
        }
        Action::Download {
            email,
            selected,
            parent,
            name,
            destination,
            separate_from,
        } => {
            let target = target(service, selected)?;
            let parent = sync_restore_parent(&app, &parent)?;
            let target_folder = confirm_destination(&parent, &name, &destination)?;
            let records = state
                .records(&data, &email)
                .map_err(|_| FAILED)?
                .select_owner(target.scope, target.device)
                .await
                .map_err(record_failure)?;
            let request = Download::load(&records, &data, target).await?;
            let target = request
                .destination(&records, &data, app.clone(), separate_from, &parent, &name)
                .await?;
            let (log, key, authorized) =
                load_verified_member(&records, Arc::new(KEY_VAULT), &data, target)
                    .await
                    .map_err(recovery_failure)?;
            confirm_content_key(&records, &log, &key.content_key)
                .await
                .map_err(recovery_failure)?;
            let storage = data.clone();
            let (target_folder, recovered) = records
                .prepare_selected(move || {
                    let recovered =
                        match recover_installation(&storage, &authorized, &target_folder) {
                            Ok(installed) => Some(installed),
                            Err(InstallError::NoPreparedInstallation) => {
                                situate_core::workspaces::preflight(&parent, &name)?;
                                None
                            }
                            Err(InstallError::PinChanged) => {
                                return Err("syncRestore.previousDestination".into());
                            }
                            Err(error) => return Err(install_failure(error)),
                        };
                    Ok::<_, String>((target_folder, recovered))
                })
                .await
                .map_err(record_failure)??;
            if let Some(installed) = recovered {
                let baseline = verify_installed_baseline(
                    &records,
                    *installed.pin(),
                    authorized,
                    &log,
                    &key.content_key,
                )
                .await
                .map_err(installed_baseline_failure)?;
                let opening_app = app.clone();
                records
                    .prepare_selected(move || {
                        bind_and_open(
                            &opening_app,
                            &data,
                            &email,
                            target,
                            &installed,
                            &authorized,
                            baseline,
                        )
                    })
                    .await
                    .map_err(record_failure)??;
                return Ok(Reply::Opened);
            }
            let stage = stage_verified_revision(
                &records,
                &data,
                &log,
                authorized,
                &key.content_key,
                MAX_STAGED_BYTES,
            )
            .await;
            let staged = match stage {
                Err(DownloadError::RevisionChanged) => {
                    let records = state
                        .records(&data, &email)
                        .map_err(|_| FAILED)?
                        .select_owner(target.scope, target.device)
                        .await
                        .map_err(record_failure)?;
                    let (latest, key, pin) =
                        load_verified_member(&records, Arc::new(KEY_VAULT), &data, target)
                            .await
                            .map_err(recovery_failure)?;
                    stage_verified_revision(
                        &records,
                        &data,
                        &latest,
                        pin,
                        &key.content_key,
                        MAX_STAGED_BYTES,
                    )
                    .await
                }
                result => result,
            }
            .map_err(download_failure)?;
            let download = staged.lease;
            drop((records, log, key));
            let storage = data.clone();
            let version = app.package_info().version.to_string();
            let assembled = tauri::async_runtime::spawn_blocking(move || {
                staged.reconstruct(&storage, &version)?.assemble()
            })
            .await
            .map_err(|_| FAILED)?
            .map_err(reconstruction_failure)?;
            let records = state
                .records(&data, &email)
                .map_err(|_| FAILED)?
                .select_owner(target.scope, target.device)
                .await
                .map_err(restore_read_failure)?;
            let (log, key, _) = load_verified_member(&records, Arc::new(KEY_VAULT), &data, target)
                .await
                .map_err(restore_verification_failure)?;
            confirm_content_key(&records, &log, &key.content_key)
                .await
                .map_err(restore_verification_failure)?;
            let opening_app = app.clone();
            records
                .prepare_selected(move || {
                    let (installed, baseline) = assembled
                        .install_new_folder(target, &target_folder)
                        .map_err(install_failure)?;
                    bind_and_open(
                        &opening_app,
                        &data,
                        &email,
                        target,
                        &installed,
                        installed.pin(),
                        baseline,
                    )
                })
                .await
                .map_err(record_failure)??;
            release(&records, download).await;
            Ok(Reply::Opened)
        }
    }
}

fn project_active_copies(
    rows: Vec<CopyCatalogRow>,
    current: UuidV4,
) -> (Vec<Uuid>, BTreeMap<Uuid, Vec<Uuid>>) {
    let mut copies = Vec::new();
    let mut approving_devices = BTreeMap::new();
    for row in rows {
        if let CopyCatalogState::Active { devices, .. } = row.state {
            let copy = uuid(row.copy);
            copies.push(copy);
            approving_devices.insert(
                copy,
                devices
                    .into_iter()
                    .filter(|(device, status)| {
                        *device != current && *status == CopyDeviceStatus::Eligible
                    })
                    .map(|(device, _)| uuid(device))
                    .collect(),
            );
        }
    }
    (copies, approving_devices)
}

#[cfg(test)]
pub(in crate::sync_account) async fn check_access(
    records: Records<'_>,
    data: &Path,
    target: RecoveryTarget,
    vault: Arc<dyn Vault>,
    load_pairing_keys: impl FnOnce() -> io::Result<recipient_keys::RecipientKeys> + Send + 'static,
) -> Result<Reply, String> {
    let records = records
        .select_owner(target.scope, target.device)
        .await
        .map_err(record_failure)?;
    selected_access(records, data, target, vault, load_pairing_keys).await
}

async fn selected_access(
    records: Records<'_>,
    data: &Path,
    target: RecoveryTarget,
    vault: Arc<dyn Vault>,
    load_pairing_keys: impl FnOnce() -> io::Result<recipient_keys::RecipientKeys> + Send + 'static,
) -> Result<Reply, String> {
    let storage = data.to_owned();
    let progress = records
        .prepare_selected(move || local_progress(&storage, target))
        .await
        .map_err(record_failure)?
        .map_err(|_| FAILED)?;
    if progress.pending == Some(PendingAdmission::Pairing) {
        let keys = tokio::time::timeout(
            RECORD_VAULT_TIMEOUT,
            records.prepare_selected(load_pairing_keys),
        )
        .await
        .map_err(|_| APPROVAL_CHECK_FAILED)?
        .map_err(approval_record_failure)?
        .map_err(|_| APPROVAL_CHECK_FAILED)?;
        return match pairing_target(target)
            .lookup_admission(
                &records,
                data,
                &PairingKeys {
                    scope: target.pin_scope(),
                    signing: &keys.signing,
                    hpke: &keys.hpke,
                },
                vault,
            )
            .await
        {
            Ok(_) => Ok(Reply::Access { unlocked: true }),
            Err(PairingError::Unconfirmed) => Ok(Reply::ApprovalPending),
            Err(PairingError::Rejected) => Err("syncRestore.approvalRejected".into()),
            Err(PairingError::Busy) => Err("syncManagement.busy".into()),
            Err(PairingError::Transport(error)) => Err(approval_record_failure(error).into()),
            Err(PairingError::Checkpoint(error)) => Err(match *error {
                RecoveryError::Transport(error) => approval_record_failure(error),
                _ => APPROVAL_CHECK_FAILED,
            }
            .into()),
            Err(_) => Err(APPROVAL_CHECK_FAILED.into()),
        };
    }
    let unlocked = progress.has_pinned_key();
    if unlocked {
        let access_failure = |error| match error {
            RecoveryError::Transport(error) => record_failure(error),
            _ => FAILED,
        };
        let (log, opened, _) = load_verified_member(&records, vault, data, target)
            .await
            .map_err(access_failure)?;
        confirm_content_key(&records, &log, &opened.content_key)
            .await
            .map_err(access_failure)?;
    }
    Ok(Reply::Access { unlocked })
}

fn approval_record_failure(error: RecordError) -> &'static str {
    match error {
        RecordError::SessionExpired
        | RecordError::SessionRetirementFailed
        | RecordError::Rejected(reqwest::StatusCode::UNAUTHORIZED) => SIGN_IN_AGAIN,
        RecordError::Rejected(reqwest::StatusCode::FORBIDDEN) => "syncRestore.approvalCheckDenied",
        RecordError::Busy => "syncManagement.busy",
        _ => APPROVAL_CHECK_FAILED,
    }
}

fn confirm_destination(
    parent: &Path,
    name: &str,
    confirmed: &str,
) -> Result<NewWorkspaceFolder, &'static str> {
    let changed = "syncRestore.destinationChanged";
    if parent.join(name).as_os_str() != confirmed {
        return Err(changed);
    }
    NewWorkspaceFolder::select(parent, name).map_err(|_| changed)
}

fn bind_and_open(
    app: &tauri::AppHandle,
    data: &Path,
    email: &str,
    target: RecoveryTarget,
    installed: &InstalledWorkspace,
    authorized: &Pin,
    baseline: Integrated,
) -> Result<(), String> {
    finish_install(
        installed,
        target,
        authorized,
        baseline,
        || remember_account(app, data, email, target.scope, target.device),
        |admission| open_sync_restore(app, admission),
    )
}

pub(in crate::sync_account) fn finish_install(
    installed: &InstalledWorkspace,
    target: RecoveryTarget,
    authorized: &Pin,
    baseline: Integrated,
    remember: impl FnOnce() -> Result<(), Failure>,
    open: impl FnOnce(&InstalledAdmission<'_>) -> Result<(), String>,
) -> Result<(), String> {
    installed
        .with_authenticated_admission(authorized, |admission| {
            if admission.pin().scope != target.pin_scope() {
                return Err("syncRestore.accountChanged".into());
            }
            record_installed_baseline(admission, baseline).map_err(|error| {
                if error.kind() == io::ErrorKind::InvalidData {
                    "syncRestore.installedRevisionChanged"
                } else {
                    INTERRUPTED
                }
            })?;
            attach_restored(admission).map_err(|_| INTERRUPTED)?;
            let _ = remember();
            open(admission)
        })
        .map_err(|error| match error {
            InstallError::PinChanged => "syncRestore.installedRevisionChanged",
            _ => "syncRestore.destinationChanged",
        })?
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum PendingAdmission {
    Pairing,
    Recovery,
}

struct RecoveryProgress {
    pending: Option<PendingAdmission>,
    pin: Option<Pin>,
}

impl RecoveryProgress {
    fn has_pinned_key(&self) -> bool {
        self.pending.is_none()
            && self
                .pin
                .is_some_and(|pin| pin.key_ref.is_some() && pin.head_revision.is_some())
    }
}

fn pairing_target(target: RecoveryTarget) -> PairingTarget {
    PairingTarget {
        binding: target.binding,
        scope: target.scope,
        device: target.device,
        returning: target.returning,
    }
}

fn local_progress(data: &Path, target: RecoveryTarget) -> io::Result<RecoveryProgress> {
    let pending = match MutationJournal::open(data, target.binding)?.pending()? {
        None => None,
        Some(pending) => {
            let key = pending.key();
            if key == pairing_target(target).mutation_key(key.operation)
                && pending.sealed_pairing_grant().is_some()
            {
                Some(PendingAdmission::Pairing)
            } else if key == target.mutation_key(key.operation)
                && pending.sealed_recovery().is_some()
            {
                Some(PendingAdmission::Recovery)
            } else {
                return Err(io::ErrorKind::InvalidData.into());
            }
        }
    };
    let pin = match PinStore::open(data, target.pin_scope())?.load() {
        Ok(pin) => Some(pin),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(error),
    };
    Ok(RecoveryProgress { pending, pin })
}

pub(super) fn target(service: [u8; 32], ids: Selection) -> Result<RecoveryTarget, &'static str> {
    let scope = Scope {
        service,
        account: protocol_id(ids.account)?,
        copy: protocol_id(ids.copy)?,
    };
    let device = protocol_id(ids.device)?;
    Ok(RecoveryTarget {
        binding: recipient_keys::receive_binding(scope, device),
        scope,
        device,
        returning: true,
    })
}

fn protocol_id(id: Uuid) -> Result<UuidV4, &'static str> {
    UuidV4::from_bytes(*id.as_bytes()).map_err(|_| FAILED)
}

fn uuid(id: UuidV4) -> Uuid {
    Uuid::from_bytes(*id.as_bytes())
}

fn record_failure(error: RecordError) -> &'static str {
    match error {
        RecordError::SessionExpired | RecordError::Rejected(reqwest::StatusCode::UNAUTHORIZED) => {
            SIGN_IN_AGAIN
        }
        RecordError::Rejected(reqwest::StatusCode::FORBIDDEN) => "syncRestore.accessDenied",
        RecordError::InvalidInput => "syncRestore.accountChanged",
        RecordError::Busy => "syncManagement.busy",
        _ => FAILED,
    }
}

fn recovery_failure(error: RecoveryError) -> &'static str {
    match error {
        RecoveryError::Protocol(situate_sync_protocol::Error::Authentication) => KEY_REJECTED,
        RecoveryError::Transport(error) => record_failure(error),
        _ => FAILED,
    }
}

fn restore_read_failure(error: RecordError) -> &'static str {
    match error {
        RecordError::ReadFailed | RecordError::ReadTimeout | RecordError::ReadConnectionFailed => {
            INTERRUPTED
        }
        other => record_failure(other),
    }
}

fn restore_verification_failure(error: RecoveryError) -> &'static str {
    match error {
        RecoveryError::Transport(error) => restore_read_failure(error),
        other => recovery_failure(other),
    }
}

fn installed_baseline_failure(error: RecoveryError) -> &'static str {
    match error {
        RecoveryError::Transport(error) => restore_read_failure(error),
        _ => "syncRestore.installedRevisionChanged",
    }
}

fn download_failure(error: DownloadError) -> &'static str {
    use situate_sync_protocol::{assembly::AssemblyError, manifest::ManifestError};
    match error {
        DownloadError::Transport(error)
        | DownloadError::Recovery(RecoveryError::Transport(error)) => match record_failure(error) {
            FAILED => INTERRUPTED,
            reason => reason,
        },
        DownloadError::Manifest(ManifestError::LimitExceeded)
        | DownloadError::Assembly(AssemblyError::StagingLimit) => "syncRestore.tooLarge",
        DownloadError::Assembly(AssemblyError::Staging(error)) | DownloadError::Staging(error) => {
            storage_failure(&error)
        }
        DownloadError::Manifest(_) | DownloadError::IncompleteInventory => {
            "syncRestore.invalidCopy"
        }
        _ => INTERRUPTED,
    }
}

fn reconstruction_failure(error: ReconstructionError) -> &'static str {
    use situate_core::content::ContentError;
    match error {
        ReconstructionError::Storage(error)
        | ReconstructionError::Content(ContentError::Io(error)) => storage_failure(&error),
        _ => "syncRestore.invalidCopy",
    }
}

fn storage_failure(error: &io::Error) -> &'static str {
    if error.kind() == io::ErrorKind::StorageFull {
        "syncRestore.diskFull"
    } else {
        INTERRUPTED
    }
}

fn install_failure(error: InstallError) -> String {
    match error {
        InstallError::DestinationOccupied => "syncRestore.destinationPending",
        InstallError::Pending | InstallError::DestinationMismatch => {
            "syncRestore.previousDestination"
        }
        InstallError::PublicationUnconfirmed(error)
            if matches!(
                error.kind(),
                io::ErrorKind::InvalidData | io::ErrorKind::NotFound
            ) =>
        {
            "syncRestore.destinationChanged"
        }
        InstallError::Storage(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            "native.workspace.folder.exists"
        }
        InstallError::Storage(error) if error.kind() == io::ErrorKind::CrossesDevices => {
            "syncRestore.sameVolume"
        }
        _ => INTERRUPTED,
    }
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_lost_connection_during_the_final_access_check_can_resume_the_download() {
        let failure = |error| restore_verification_failure(RecoveryError::Transport(error));
        for error in [
            RecordError::ReadFailed,
            RecordError::ReadTimeout,
            RecordError::ReadConnectionFailed,
        ] {
            assert_eq!(failure(error), INTERRUPTED);
        }
        assert_eq!(failure(RecordError::SessionExpired), SIGN_IN_AGAIN);
        assert_eq!(
            failure(RecordError::Rejected(reqwest::StatusCode::FORBIDDEN)),
            "syncRestore.accessDenied"
        );
        assert_eq!(
            restore_verification_failure(RecoveryError::PinMismatch),
            FAILED
        );
    }

    #[test]
    fn an_interrupted_installation_check_does_not_report_a_revision_mismatch() {
        assert_eq!(
            installed_baseline_failure(RecoveryError::Transport(RecordError::ReadTimeout)),
            INTERRUPTED
        );
        assert_eq!(
            installed_baseline_failure(RecoveryError::PinMismatch),
            "syncRestore.installedRevisionChanged"
        );
    }

    #[test]
    fn expired_sessions_require_sign_in_but_denied_access_does_not() {
        use reqwest::StatusCode;
        assert_eq!(record_failure(RecordError::SessionExpired), SIGN_IN_AGAIN);
        assert_eq!(
            record_failure(RecordError::Rejected(StatusCode::UNAUTHORIZED)),
            SIGN_IN_AGAIN
        );
        assert_eq!(
            record_failure(RecordError::Rejected(StatusCode::FORBIDDEN)),
            "syncRestore.accessDenied"
        );
        let denied = RecoveryError::Transport(RecordError::Rejected(StatusCode::FORBIDDEN));
        assert_eq!(
            download_failure(DownloadError::Recovery(denied)),
            "syncRestore.accessDenied"
        );
    }

    #[test]
    fn an_expired_session_stays_distinct_from_an_approval_check_failure() {
        assert_eq!(
            approval_record_failure(RecordError::SessionExpired),
            SIGN_IN_AGAIN
        );
        assert_eq!(
            approval_record_failure(RecordError::SessionRetirementFailed),
            SIGN_IN_AGAIN
        );
        assert_eq!(
            approval_record_failure(RecordError::ReadFailed),
            APPROVAL_CHECK_FAILED
        );
    }

    #[test]
    fn catalog_lists_only_other_eligible_devices_on_the_exact_active_copy() {
        let id = || protocol_id(Uuid::new_v4()).unwrap();
        let (active, retired, other, current, peer, signed_out) =
            (id(), id(), id(), id(), id(), id());
        let rows = vec![
            CopyCatalogRow {
                copy: active,
                state: CopyCatalogState::Active {
                    tip: [1; 32],
                    devices: vec![
                        (current, CopyDeviceStatus::Eligible),
                        (peer, CopyDeviceStatus::Eligible),
                        (signed_out, CopyDeviceStatus::SignedOut),
                    ],
                },
            },
            CopyCatalogRow {
                copy: retired,
                state: CopyCatalogState::Superseded { successor: other },
            },
            CopyCatalogRow {
                copy: other,
                state: CopyCatalogState::Active {
                    tip: [2; 32],
                    devices: vec![],
                },
            },
        ];
        let (copies, devices) = project_active_copies(rows, current);
        assert_eq!(copies, [uuid(active), uuid(other)]);
        assert_eq!(devices[&uuid(active)], [uuid(peer)]);
        assert!(devices[&uuid(other)].is_empty());
        assert!(!devices.contains_key(&uuid(retired)));
    }

    #[test]
    fn an_unlocked_workspace_requires_a_key_not_just_a_verified_predecessor() {
        let data = tempfile::tempdir().unwrap();
        let selected = target(
            [1; 32],
            Selection {
                account: Uuid::new_v4(),
                device: Uuid::new_v4(),
                copy: Uuid::new_v4(),
            },
        )
        .unwrap();
        let scope = selected.pin_scope();
        let pins = PinStore::open(data.path(), scope).unwrap();
        let predecessor = Pin {
            scope,
            genesis_key: [2; 32],
            counter: 1,
            entry_hash: [3; 32],
            epoch: std::num::NonZeroU64::MIN,
            recovery_generation: std::num::NonZeroU64::MIN,
            head_revision: Some([4; 32]),
            key_ref: None,
        };
        pins.initialize_new(&predecessor).unwrap();
        let progress = local_progress(data.path(), selected).unwrap();
        assert!(!progress.has_pinned_key());
        assert!(progress.pin == Some(predecessor));
        let ready = Pin {
            key_ref: situate_core::sync_pin::KeyRef::new(Uuid::new_v4()),
            ..predecessor
        };
        pins.compare_and_replace(&predecessor, &ready).unwrap();
        assert!(
            local_progress(data.path(), selected)
                .unwrap()
                .has_pinned_key()
        );
    }

    #[test]
    fn a_recovery_key_admission_does_not_resume_as_device_approval() {
        use situate_core::sync_mutation_journal::PendingMutation;

        let data = tempfile::tempdir().unwrap();
        let selected = target(
            [1; 32],
            Selection {
                account: Uuid::new_v4(),
                device: Uuid::new_v4(),
                copy: Uuid::new_v4(),
            },
        )
        .unwrap();
        let pending =
            PendingMutation::new(selected.binding, selected.mutation_key([2; 32]), vec![1])
                .unwrap()
                .with_sealed_recovery(vec![2])
                .unwrap();
        MutationJournal::open(data.path(), selected.binding)
            .unwrap()
            .prepare(&pending)
            .unwrap();
        let progress = local_progress(data.path(), selected).unwrap();
        assert!(progress.pending == Some(PendingAdmission::Recovery));
        assert!(!progress.has_pinned_key());
    }

    #[test]
    fn destination_confirmation_matches_the_selected_parent_and_one_new_child_name() {
        let parent = tempfile::tempdir().unwrap();
        let root = parent.path().canonicalize().unwrap();
        let exact = root.join("Restored");
        assert!(confirm_destination(&root, "Restored", exact.to_str().unwrap()).is_ok());
        let different = root.join("Not confirmed");
        assert!(confirm_destination(&root, "Restored", different.to_str().unwrap()).is_err());
        let escape = root.join("../Outside");
        assert!(confirm_destination(&root, "../Outside", escape.to_str().unwrap()).is_err());
        assert!(!exact.exists());
    }
}
