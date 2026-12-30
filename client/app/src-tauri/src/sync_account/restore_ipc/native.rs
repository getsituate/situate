use std::{collections::BTreeMap, io, path::Path, sync::Arc};

use ring::rand::{SecureRandom, SystemRandom};
use situate_core::{
    sync_mutation_journal::MutationJournal,
    sync_pin::{Pin, PinStore},
    sync_portable_inventory::{
        InstallError, InstalledAdmission, InstalledWorkspace, NewWorkspaceFolder,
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
        reconstruct::{ReconstructionError, invalid_plugin_manifest, required_update},
        records::{RecordError, Records},
        recovery::{
            RecoveryAttempt, RecoveryError, RecoveryKeys, RecoveryTarget, confirm_content_key,
            key_handoff::KEY_VAULT, load_verified_member,
        },
        setup::{
            binding::{attach_restored, check_restore_destination},
            creator::published_creator_pin,
            exchange::{Integrated, record_installed_baseline, runtime::remember_account},
        },
    },
    workspaces::{open_sync_restore, sync_restore_parent},
};

const UNAVAILABLE: &str = "syncRestore.unavailable";
const FAILED: &str = "syncRestore.failed";
const INTERRUPTED: &str = "syncRestore.interrupted";
const KEY_REJECTED: &str = "syncRestore.keyRejected";
const SIGN_IN_AGAIN: &str = "syncRestore.signInAgain";
const APPROVAL_CHECK_FAILED: &str = "syncRestore.approvalCheckFailed";
const PAGE_SIZE: u8 = 32;

pub(super) async fn restore(
    app: tauri::AppHandle,
    window: String,
    request: Action,
    progress: Option<tauri::ipc::Channel<u8>>,
) -> Result<Reply, String> {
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
    if !crate::sync_pilot::preference(&data, None).map_err(|_| FAILED)? {
        return Err(UNAVAILABLE.into());
    }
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
            if progress.grant(target).is_some() {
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
        Action::Download {
            email,
            selected,
            parent,
            name,
            destination,
        } => {
            let target = target(service, selected)?;
            let parent = sync_restore_parent(&app, &parent)?;
            let target_folder = confirm_destination(&parent, &name, &destination)?;
            #[cfg(target_os = "ios")]
            let destination = parent
                .join(&name)
                .into_os_string()
                .into_string()
                .map_err(|_| "syncRestore.destinationChanged")?;
            let records = state
                .records(&data, &email)
                .map_err(|_| FAILED)?
                .select_owner(target.scope, target.device)
                .await
                .map_err(record_failure)?;
            let storage = data.clone();
            let target = records
                .prepare_selected(move || {
                    situate_core::workspaces::preflight(&parent, &name)?;
                    download_target(&storage, target)
                })
                .await
                .map_err(record_failure)??;
            let (log, key, authorized) =
                load_verified_member(&records, Arc::new(KEY_VAULT), &data, target)
                    .await
                    .map_err(recovery_failure)?;
            confirm_content_key(&records, &log, &key.content_key)
                .await
                .map_err(recovery_failure)?;
            let staged = stage_verified_revision(
                &records,
                &data,
                &log,
                authorized,
                &key.content_key,
                MAX_STAGED_BYTES,
                |percent| {
                    if let Some(channel) = &progress {
                        let _ = channel.send(percent);
                    }
                },
            )
            .await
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
            let result = records
                .prepare_selected(move || {
                    check_restore_destination(&data, &destination, &assembled.workspace, service)
                        .map_err(|_| "syncRestore.destinationChanged")?;
                    let (copy, installed, baseline) = assembled
                        .install_copy(&data, target, &key.content_key, &KEY_VAULT, &target_folder)
                        .map_err(install_failure)?;
                    finish_install(
                        &installed,
                        copy,
                        baseline,
                        || remember_account(&opening_app, &data, &email, copy.scope, copy.device),
                        |admission| open_sync_restore(&opening_app, &window, admission),
                    )
                })
                .await
                .map_err(record_failure)?;
            release(&records, download).await;
            result?;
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
    let grant = progress.grant(target);
    if let Some(target) = grant {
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
    Ok(Reply::Access {
        unlocked: grant.is_some(),
    })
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
    #[cfg(target_os = "ios")]
    let matches = situate_core::workspaces::sync_destination(&parent.join(name))
        .is_ok_and(|location| location.id == confirmed);
    #[cfg(not(target_os = "ios"))]
    let matches = {
        let display = crate::workspaces::workspace_display_path(parent.to_str().ok_or(changed)?);
        Path::new(&display).join(name).as_os_str() == confirmed
    };
    if !matches {
        return Err(changed);
    }
    NewWorkspaceFolder::select(parent, name).map_err(|_| changed)
}

pub(in crate::sync_account) fn finish_install(
    installed: &InstalledWorkspace,
    target: RecoveryTarget,
    baseline: Integrated,
    remember: impl FnOnce() -> Result<(), Failure>,
    open: impl FnOnce(&InstalledAdmission<'_>) -> Result<(), String>,
) -> Result<(), String> {
    installed
        .with_admission(|admission| {
            if admission.pin().scope != target.pin_scope() {
                return Err("syncRestore.accountChanged".into());
            }
            record_installed_baseline(admission, baseline)
                .and_then(|_| attach_restored(admission))
                .map_err(|_| "syncRestore.installedRevisionChanged")?;
            let _ = remember();
            open(admission)
        })
        .map_err(|_| "syncRestore.installedRevisionChanged")?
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
    fn grant(&self, selection: RecoveryTarget) -> Option<RecoveryTarget> {
        let pin = self.pin?;
        if self.pending.is_some() || pin.key_ref.is_none() || pin.head_revision.is_none() {
            return None;
        }
        Some(RecoveryTarget {
            binding: pin.scope.binding,
            ..selection
        })
    }
}

pub(in crate::sync_account) fn download_target(
    data: &Path,
    selection: RecoveryTarget,
) -> Result<RecoveryTarget, String> {
    local_progress(data, selection)
        .map_err(|_| FAILED)?
        .grant(selection)
        .ok_or_else(|| FAILED.to_owned())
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
        Err(error) if error.kind() == io::ErrorKind::NotFound && pending.is_none() => {
            published_creator_pin(data, target.pin_scope())?
        }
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

fn download_failure(error: DownloadError) -> &'static str {
    use situate_sync_protocol::{assembly::AssemblyError, manifest::ManifestError};
    match error {
        DownloadError::Transport(error)
        | DownloadError::Recovery(RecoveryError::Transport(error)) => restore_read_failure(error),
        DownloadError::Manifest(ManifestError::LimitExceeded)
        | DownloadError::Assembly(AssemblyError::StagingLimit) => "syncRestore.tooLarge",
        DownloadError::Assembly(AssemblyError::Staging(error)) | DownloadError::Staging(error) => {
            storage_failure(&error)
        }
        DownloadError::RevisionChanged => "syncRestore.revisionChanged",
        _ => "syncRestore.invalidCopy",
    }
}

fn reconstruction_failure(error: ReconstructionError) -> String {
    use situate_core::content::ContentError;

    let (ReconstructionError::Storage(error)
    | ReconstructionError::Content(ContentError::Io(error))) = error
    else {
        return "syncRestore.invalidCopy".into();
    };
    if let Some(migration) = required_update(&error) {
        return crate::workspace_preparation::migration_message(migration);
    }
    if invalid_plugin_manifest(&error) {
        return "syncRestore.pluginManifestUnreadable".into();
    }
    storage_failure(&error).into()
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
        InstallError::DestinationOccupied => "native.workspace.folder.exists",
        InstallError::PublicationUnconfirmed(_) => "syncRestore.checkFolder",
        InstallError::PinChanged => "syncRestore.revisionChanged",
        InstallError::Storage(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            "native.workspace.folder.exists"
        }
        InstallError::Storage(error) if error.kind() == io::ErrorKind::CrossesDevices => {
            "syncRestore.sameVolume"
        }
        InstallError::Storage(error) => storage_failure(&error),
    }
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restore_reports_the_minimum_app_version_without_publishing_a_folder() {
        use situate_core::sync_portable_inventory::{capture_header, stage_header};
        use std::fs;

        let source = tempfile::tempdir().unwrap();
        let marker = source.path().join(".situate");
        fs::create_dir(&marker).unwrap();
        fs::write(
            marker.join("workspace.json"),
            br#"{"version":1,"id":"1d44dd21-3194-42cc-bb00-a2a8e77456ca"}"#,
        )
        .unwrap();
        fs::write(marker.join("migrations.json"), br#"{"minimumAppVersion":"2026.12.42","minimumReaderEpoch":4,"lastAppliedMigration":4}"#).unwrap();
        let header = capture_header(source.path()).unwrap();
        let staging = tempfile::tempdir().unwrap();
        let error = stage_header(&header, staging.path(), "0.1.6").unwrap_err();
        let message = reconstruction_failure(error.into());
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&message).unwrap(),
            serde_json::json!({
                "key": "native.workspace.migration.updateRequired",
                "params": {"version": "2026.12.42"},
            })
        );
        assert!(fs::read_dir(staging.path()).unwrap().next().is_none());
        stage_header(&header, staging.path(), "2026.12.42").unwrap();
    }

    #[test]
    fn restore_keeps_storage_and_inventory_failures_distinct_from_updates() {
        let storage =
            |kind| reconstruction_failure(ReconstructionError::Storage(io::Error::from(kind)));
        let manifest = io::Error::other(situate_core::plugins::PluginError::InvalidManifest);
        assert_eq!(
            reconstruction_failure(manifest.into()),
            "syncRestore.pluginManifestUnreadable"
        );
        assert_eq!(storage(io::ErrorKind::StorageFull), "syncRestore.diskFull");
        assert_eq!(storage(io::ErrorKind::PermissionDenied), INTERRUPTED);
        assert_eq!(
            reconstruction_failure(ReconstructionError::Inventory),
            "syncRestore.invalidCopy"
        );
    }

    #[test]
    fn a_lost_connection_during_the_final_access_check_is_not_an_authorization_failure() {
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
        assert!(progress.grant(selected).is_none());
        assert!(progress.pin == Some(predecessor));
        let ready = Pin {
            key_ref: situate_core::sync_pin::KeyRef::new(Uuid::new_v4()),
            ..predecessor
        };
        pins.compare_and_replace(&predecessor, &ready).unwrap();
        assert!(
            local_progress(data.path(), selected)
                .unwrap()
                .grant(selected)
                .is_some()
        );
    }

    #[test]
    fn restore_uses_the_creator_grant_but_never_skips_a_pending_recovery() {
        use situate_core::sync_mutation_journal::{MutationKey, PendingMutation};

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
        let creator = RecoveryTarget {
            binding: Uuid::new_v4(),
            ..selected
        };
        let journal = MutationJournal::open(data.path(), creator.binding).unwrap();
        let genesis = PendingMutation::new(
            creator.binding,
            MutationKey {
                action: 0,
                ..creator.mutation_key([3; 32])
            },
            vec![1],
        )
        .unwrap();
        journal.prepare(&genesis).unwrap();
        journal
            .record_creator_completion(&genesis, [4; 32])
            .unwrap();
        assert!(local_progress(data.path(), selected).is_err());
        let published = Pin {
            scope: creator.pin_scope(),
            genesis_key: [5; 32],
            counter: 1,
            entry_hash: [6; 32],
            epoch: std::num::NonZeroU64::MIN,
            recovery_generation: std::num::NonZeroU64::MIN,
            head_revision: Some([7; 32]),
            key_ref: situate_core::sync_pin::KeyRef::new(Uuid::new_v4()),
        };
        PinStore::open(data.path(), published.scope)
            .unwrap()
            .initialize_new(&published)
            .unwrap();
        assert_eq!(
            download_target(data.path(), selected).unwrap().binding,
            creator.binding
        );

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
        assert!(progress.grant(selected).is_none());
    }

    #[test]
    fn destination_confirmation_matches_the_selected_parent_and_one_new_child_name() {
        let parent = tempfile::tempdir().unwrap();
        let root = parent.path().canonicalize().unwrap();
        let exact = root.join("Restored");
        let location = situate_core::workspaces::location(&root).unwrap();
        let entry = crate::workspaces::Entry::from(&location);
        let visible = Path::new(&entry.display).join("Restored");
        assert!(confirm_destination(&root, "Restored", visible.to_str().unwrap()).is_ok());
        let different = root.join("Not confirmed");
        assert!(confirm_destination(&root, "Restored", different.to_str().unwrap()).is_err());
        let escape = root.join("../Outside");
        assert!(confirm_destination(&root, "../Outside", escape.to_str().unwrap()).is_err());
        assert!(!exact.exists());
    }
}
