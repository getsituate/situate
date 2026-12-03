use std::{collections::BTreeMap, io, path::Path};

use ring::rand::{SecureRandom, SystemRandom};
use situate_core::{
    sync_mutation_journal::MutationJournal,
    sync_pin::{Pin, PinStore},
    sync_portable_inventory::{
        InstallError, InstalledAdmission, InstalledWorkspace, NewWorkspaceFolder,
        retire_unpublished_installation,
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
        client::RECORD_VAULT_TIMEOUT,
        download::DownloadError,
        portable::MAX_STAGED_BYTES,
        recipient_keys,
        reconstruct::{ReconstructionError, recover_new_folder_installation},
        records::RecordError,
        recovery::{RecoveryAttempt, RecoveryError, RecoveryKeys, RecoveryTarget},
        setup::{binding::attach_restored, exchange::runtime::remember_account},
    },
    workspaces::{open_sync_restore, sync_restore_parent},
};

const UNAVAILABLE: &str = "syncRestore.unavailable";
const FAILED: &str = "syncRestore.failed";
const INTERRUPTED: &str = "syncRestore.interrupted";
const KEY_REJECTED: &str = "syncRestore.keyRejected";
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
            let records = state.records(&data, &email).map_err(|_| FAILED)?;
            let (records, owner) = records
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
            Ok(Reply::Catalog {
                account: current.0,
                device: current.1,
                copies,
                approving_devices,
                next,
            })
        }
        Action::Access { email, selected } => {
            let target = target(service, selected)?;
            let unlocked = progress(&state, &data, &email, target)
                .await?
                .has_pinned_key();
            if unlocked {
                state
                    .reopen_recovered_copy(&data, &email, target)
                    .await
                    .map_err(recovery_failure)?;
            }
            Ok(Reply::Access { unlocked })
        }
        Action::Unlock {
            email,
            selected,
            key,
        } => {
            let key = Zeroizing::new(key);
            let recovery = RecoveryKey::parse(key.trim()).map_err(|_| KEY_REJECTED)?;
            drop(key);
            let target = target(service, selected)?;
            let records = state
                .records(&data, &email)
                .map_err(|_| FAILED)?
                .select_owner(target.scope, target.device)
                .await
                .map_err(record_failure)?;
            let storage = data.clone();
            let (pending, pinned, keys) = tokio::time::timeout(
                RECORD_VAULT_TIMEOUT,
                records.prepare_selected(move || {
                    let progress = local_progress(&storage, target)?;
                    if progress.has_pinned_key() {
                        return Err(io::Error::other("Recovery already complete"));
                    }
                    let keys = recipient_keys::RecipientKeys::load(
                        &recipient_keys::VAULT,
                        target.scope,
                        target.device,
                        !progress.pending && progress.pin.is_none(),
                    )?;
                    Ok::<_, io::Error>((progress.pending, progress.pin.is_some(), keys))
                }),
            )
            .await
            .map_err(|_| FAILED)?
            .map_err(record_failure)?
            .map_err(|_| FAILED)?;
            drop(records);
            let attempt = if pending {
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
                        returning: pinned,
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
        Action::Retire { email, selected } => {
            let target = target(service, selected)?;
            let records = state
                .records(&data, &email)
                .map_err(|_| FAILED)?
                .select_owner(target.scope, target.device)
                .await
                .map_err(record_failure)?;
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
        } => {
            let target = target(service, selected)?;
            let parent = sync_restore_parent(&app, &parent)?;
            let target_folder = confirm_destination(&parent, &name, &destination)?;
            state
                .reopen_recovered_copy(&data, &email, target)
                .await
                .map_err(recovery_failure)?;
            let records = state
                .records(&data, &email)
                .map_err(|_| FAILED)?
                .select_owner(target.scope, target.device)
                .await
                .map_err(record_failure)?;
            let storage = data.clone();
            let saved_email = email.clone();
            let opening_app = app.clone();
            let result = records
                .prepare_selected(move || {
                    match recover_new_folder_installation(&storage, target, &target_folder) {
                        Ok(installed) => {
                            bind_and_open(
                                &opening_app,
                                &storage,
                                &saved_email,
                                target,
                                &installed,
                            )?;
                            Ok(None)
                        }
                        Err(InstallError::Storage(error))
                            if error.kind() == io::ErrorKind::NotFound =>
                        {
                            situate_core::workspaces::preflight(&parent, &name)?;
                            Ok(Some(target_folder))
                        }
                        Err(InstallError::PinChanged) => {
                            Err("syncRestore.previousDestination".into())
                        }
                        Err(InstallError::Storage(error))
                            if error.kind() == io::ErrorKind::InvalidData =>
                        {
                            Err("syncRestore.previousDestination".into())
                        }
                        Err(error) => Err(install_failure(error)),
                    }
                })
                .await
                .map_err(record_failure)??;
            drop(records);
            let Some(target_folder) = result else {
                return Ok(Reply::Opened);
            };
            let staged = state
                .stage_recovered_copy(&data, &email, target, MAX_STAGED_BYTES)
                .await
                .map_err(download_failure)?;
            let storage = data.clone();
            let version = app.package_info().version.to_string();
            let assembled = tauri::async_runtime::spawn_blocking(move || {
                staged.reconstruct(&storage, &version)?.assemble()
            })
            .await
            .map_err(|_| FAILED)?
            .map_err(reconstruction_failure)?;
            state
                .reopen_recovered_copy(&data, &email, target)
                .await
                .map_err(recovery_failure)?;
            let records = state
                .records(&data, &email)
                .map_err(|_| FAILED)?
                .select_owner(target.scope, target.device)
                .await
                .map_err(record_failure)?;
            let opening_app = app.clone();
            records
                .prepare_selected(move || {
                    let installed = assembled
                        .install_new_folder(target, &target_folder)
                        .map_err(install_failure)?;
                    bind_and_open(&opening_app, &data, &email, target, &installed)
                })
                .await
                .map_err(record_failure)??;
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

async fn progress(
    state: &Service,
    data: &Path,
    email: &str,
    target: RecoveryTarget,
) -> Result<RecoveryProgress, String> {
    let records = state
        .records(data, email)
        .map_err(|_| FAILED)?
        .select_owner(target.scope, target.device)
        .await
        .map_err(record_failure)?;
    let storage = data.to_owned();
    records
        .prepare_selected(move || local_progress(&storage, target))
        .await
        .map_err(record_failure)?
        .map_err(|_| FAILED.into())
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
) -> Result<(), String> {
    finish_install(
        installed,
        target,
        || remember_account(app, data, email, target.scope, target.device),
        |admission| open_sync_restore(app, admission),
    )
}

pub(in crate::sync_account) fn finish_install(
    installed: &InstalledWorkspace,
    target: RecoveryTarget,
    remember: impl FnOnce() -> Result<(), Failure>,
    open: impl FnOnce(&InstalledAdmission<'_>) -> Result<(), String>,
) -> Result<(), String> {
    installed
        .with_admission(|admission| {
            if admission.pin().scope != target.pin_scope() {
                return Err("syncRestore.accountChanged".into());
            }
            attach_restored(admission).map_err(|_| INTERRUPTED)?;
            let _ = remember();
            open(admission)
        })
        .map_err(|error| match error {
            InstallError::PinChanged => "syncRestore.installedRevisionChanged",
            _ => "syncRestore.destinationChanged",
        })?
}

struct RecoveryProgress {
    pending: bool,
    pin: Option<Pin>,
}

impl RecoveryProgress {
    fn has_pinned_key(&self) -> bool {
        !self.pending
            && self
                .pin
                .is_some_and(|pin| pin.key_ref.is_some() && pin.head_revision.is_some())
    }
}

fn local_progress(data: &Path, target: RecoveryTarget) -> io::Result<RecoveryProgress> {
    let pending = MutationJournal::open(data, target.binding)?
        .pending()?
        .is_some();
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
        RecordError::SessionExpired => "syncPilot.signInAgain",
        RecordError::Rejected(status) if status == reqwest::StatusCode::UNAUTHORIZED => {
            "syncPilot.signInAgain"
        }
        RecordError::InvalidInput => "syncRestore.accountChanged",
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
        InstallError::Pending => "syncRestore.previousDestination",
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
    fn catalog_lists_only_other_eligible_devices_on_the_exact_active_copy() {
        let id = || protocol_id(Uuid::new_v4()).unwrap();
        let (active, retired, other, current, peer, fenced) = (id(), id(), id(), id(), id(), id());
        let rows = vec![
            CopyCatalogRow {
                copy: active,
                state: CopyCatalogState::Active {
                    tip: [1; 32],
                    devices: vec![
                        (current, CopyDeviceStatus::Eligible),
                        (peer, CopyDeviceStatus::Eligible),
                        (fenced, CopyDeviceStatus::FencedOrRetired),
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
