use std::{io, path::Path};

use situate_core::{
    sync_mutation_journal::MutationJournal, sync_pin::PinScope,
    sync_portable_inventory::validate_workspace_inventory, sync_reconciliation::OwnerStates,
};
use tauri::{AppHandle, Emitter, Manager, Runtime};

use super::{Phase, Reply, Status, current_task};
use crate::{
    sync_account::{
        Service,
        setup::{
            exchange::{cursor::Store, fingerprint},
            product,
        },
        setup_ipc::Transfer,
        upload::{PrepareError, WorkspaceRecords},
    },
    workspaces::AuthorizationSession,
};

pub(crate) enum Blocked {
    Exchange(Status),
    FirstUpload(Transfer),
    Unavailable,
}

impl Blocked {
    pub(crate) fn report<R: Runtime>(
        self,
        app: &AppHandle<R>,
        window: &str,
        scope: &str,
    ) -> Result<(), String> {
        match self {
            Self::Exchange(status) => app.emit_to(
                window,
                "workspace-sync-runtime-close-requested",
                Reply {
                    scope: scope.to_owned(),
                    status: Some(status),
                    preserved_files: vec![],
                },
            ),
            Self::FirstUpload(transfer) => app.emit_to(
                window,
                "workspace-sync-close-requested",
                serde_json::json!({"scope": scope, "transfer": transfer}),
            ),
            Self::Unavailable => app.emit_to(
                window,
                "workspace-sync-runtime-close-requested",
                Reply {
                    scope: scope.to_owned(),
                    status: None,
                    preserved_files: vec![],
                },
            ),
        }
        .map_err(|_| "native.workspace.operation.failed".into())
    }
}

/// The selected participant is close-ready and its operation lease is held.
pub(crate) fn check<R: Runtime>(
    app: &AppHandle<R>,
    scope: &str,
    window: &str,
    authorization: &AuthorizationSession,
) -> Option<Blocked> {
    let (location, _) = authorization.file_context();
    let service = app.try_state::<Service>()?;
    let http = service.local_http().filter(|http| http.is_https())?;
    if !location.supports_sync() {
        return None;
    }
    let Ok(data) = app.path().app_local_data_dir() else {
        return Some(Blocked::Unavailable);
    };
    match crate::sync_pilot::preference(&data, None) {
        Ok(false) => return None,
        Err(_) => return Some(Blocked::Unavailable),
        Ok(true) => {}
    }
    let Some(task) = current_task(app, scope).filter(|task| {
        task.window == window
            && task.authorization.identity() == authorization.identity()
            && !task.cancel.is_cancelled()
    }) else {
        return close_setup(app, &data, &location, http.service_namespace());
    };
    let probe = task.binding.sync_enabled().and_then(|enabled| {
        if enabled {
            let state = probe(task.binding.data(), task.binding.pin_scope(), authorization)?;
            task.binding.recheck()?;
            Ok(state)
        } else {
            Ok(LocalState::Clean)
        }
    });
    match probe {
        Ok(LocalState::Clean) => None,
        pending => Some(match task.status() {
            Some(status) if status.phase != Phase::Paused => {
                Blocked::Exchange(close_status(status, pending))
            }
            _ => Blocked::Unavailable,
        }),
    }
}

fn close_setup<R: Runtime>(
    app: &AppHandle<R>,
    data: &Path,
    location: &situate_core::workspaces::Location,
    namespace: situate_sync_protocol::Id,
) -> Option<Blocked> {
    match product::close_without_exchange(app, data, location, namespace) {
        Ok(transfer) => transfer.map(Blocked::FirstUpload),
        Err(_) => Some(Blocked::Unavailable),
    }
}

#[derive(Debug, PartialEq, Eq)]
enum LocalState {
    Clean,
    Pending,
}

fn probe(
    data: &Path,
    scope: PinScope,
    authorization: &AuthorizationSession,
) -> io::Result<LocalState> {
    // Exchange can hold the cursor while seeking this workspace lease. Cursor,
    // journal, and content ownership must all fail rather than wait on contention.
    let cursor = Store::acquire(data, scope)?;
    if MutationJournal::open(data, scope.binding)?
        .pending()?
        .is_some()
    {
        return Ok(LocalState::Pending);
    }
    let state = cursor.load()?;
    let integrated = state.integrated.ok_or(io::ErrorKind::NotFound)?;
    Ok(if matches_confirmed(authorization, integrated.domains)? {
        LocalState::Clean
    } else {
        LocalState::Pending
    })
}

fn matches_confirmed(
    authorization: &AuthorizationSession,
    expected: OwnerStates,
) -> io::Result<bool> {
    authorization
        .capture_at_close(|root, workspace, store| {
            validate_workspace_inventory(root)?;
            if !WorkspaceRecords::matches_confirmed(
                root,
                workspace,
                &expected,
                authorization.chat_trees(),
            )? {
                return Ok(false);
            }
            // Working files may have changed outside Situate without advancing any device-local counter.
            let current = store
                .verify_sync_history(root, |roots| {
                    fingerprint::file_history(roots) == expected.files
                })
                .map_err(PrepareError::Content)?;
            validate_workspace_inventory(root)?;
            Ok(current)
        })
        .map_err(|_| io::ErrorKind::InvalidData.into())
}

fn close_status(mut status: Status, probe: io::Result<LocalState>) -> Status {
    status.phase = match (status.phase, probe) {
        (phase, _) if phase == Phase::SignInRequired || phase.needs_resolution() => phase,
        (_, Err(_)) => Phase::Unavailable,
        (Phase::Quiet, _) => Phase::Pending,
        (phase, _) => phase,
    };
    status.known_pending = true;
    status.check_id = None;
    status
}

#[cfg(test)]
mod tests {
    use std::{fs, sync::atomic::Ordering};

    use situate_core::{
        content::Draft,
        sync_mutation_journal::{MutationKey, PendingMutation},
    };
    use situate_sync_protocol::{Head, UnitRef};
    use uuid::Uuid;

    use super::*;
    use crate::{
        sync_account::{
            setup::exchange::cursor::{Cursor, ExactHead, Integrated},
            upload::capture_open_workspace,
        },
        workspaces::sync_capture_tests::{Source, WINDOW},
    };

    fn scope() -> PinScope {
        PinScope {
            binding: Uuid::new_v4(),
            service: [1; 32],
            account: Uuid::new_v4(),
            device: Uuid::new_v4(),
            copy: Uuid::new_v4(),
        }
    }

    fn integrate(source: &Source, scope: PinScope) {
        let data = source.data.path();
        let capture =
            capture_open_workspace(&source.state, WINDOW, &source.authorization, || false, data)
                .unwrap();
        let head = Head::new(
            [2; 32],
            UnitRef::new([3; 32], 256, [4; 32]).unwrap(),
            vec![],
            None,
            [7; 20],
        )
        .unwrap();
        let mut cursor = Cursor::default();
        cursor.integrate(Integrated {
            head: ExactHead::new(1, &head),
            domains: fingerprint::capture(&capture.snapshot),
        });
        Store::acquire(data, scope).unwrap().save(cursor).unwrap();
    }

    #[test]
    fn unavailable_setup_state_requires_a_close_choice() {
        let source = Source::new();
        let (location, _) = source.authorization.file_context();
        let app = tauri::test::mock_app();
        let check = |data: &Path| close_setup(app.handle(), data, &location, [1; 32]);
        assert!(check(source.data.path()).is_none());
        assert!(matches!(
            check(&source.data.path().join("missing")),
            Some(Blocked::Unavailable)
        ));
    }

    #[cfg(unix)]
    #[test]
    fn confirmed_close_does_not_need_writable_export_storage() {
        use std::os::unix::fs::PermissionsExt;

        let source = Source::new();
        let scope = scope();
        let data = source.data.path();
        integrate(&source, scope);
        MutationJournal::open(data, scope.binding)
            .unwrap()
            .pending()
            .unwrap();
        let (_, files) = source.authorization.file_context();
        files.close_ready.store(true, Ordering::Release);

        let original = fs::metadata(data).unwrap().permissions();
        fs::set_permissions(data, fs::Permissions::from_mode(0o500)).unwrap();
        let staging = crate::sync_account::portable::staging_dir(data, ".sync-capture-");
        let result = probe(data, scope, &source.authorization);
        fs::set_permissions(data, original).unwrap();
        assert_eq!(staging.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
        assert_eq!(result.unwrap(), LocalState::Clean);
    }

    #[test]
    fn a_changed_chat_requires_synchronization_even_when_file_history_is_current() {
        let source = Source::new();
        let scope = scope();
        let data = source.data.path();
        integrate(&source, scope);
        let (location, files) = source.authorization.file_context();
        let storage =
            situate_core::ai_storage::Storage::open(Path::new(&location.handle), &location.id)
                .unwrap();
        storage
            .create_conversation("after-confirmation", "A saved conversation")
            .unwrap();
        files.close_ready.store(true, Ordering::Release);

        assert_eq!(
            probe(data, scope, &source.authorization).unwrap(),
            LocalState::Pending
        );
        assert!(
            storage
                .read_conversation("after-confirmation")
                .unwrap()
                .is_some()
        );
    }

    #[test]
    fn final_close_rechecks_after_flushed_draft_and_again_after_exchange() {
        let source = Source::new();
        let scope = scope();
        let data = source.data.path();
        let (_, files) = source.authorization.file_context();
        let check = || probe(data, scope, &source.authorization).unwrap();
        integrate(&source, scope);
        files.close_ready.store(true, Ordering::Release);
        assert_eq!(check(), LocalState::Clean);

        crate::files::resume_close(&files);
        let stamp = source
            .state
            .sync_capture_stamp(WINDOW, &source.authorization, || false)
            .unwrap();
        source
            .state
            .with_sync_writer(
                WINDOW,
                &source.authorization,
                || false,
                &stamp,
                |_, _, store| {
                    store
                        .stage_draft(&Draft {
                            path: "Unsent.md".into(),
                            base: None,
                            text: "Flushed at close".into(),
                        })
                        .unwrap();
                },
            )
            .unwrap();
        files.close_ready.store(true, Ordering::Release);
        assert_eq!(check(), LocalState::Pending);

        crate::files::resume_close(&files);
        integrate(&source, scope);
        let stamp = source
            .state
            .sync_capture_stamp(WINDOW, &source.authorization, || false)
            .unwrap();
        source
            .state
            .with_sync_writer(
                WINDOW,
                &source.authorization,
                || false,
                &stamp,
                |_, _, store| {
                    store
                        .create_text("New.md", "Saved after the check")
                        .unwrap();
                },
            )
            .unwrap();
        files.close_ready.store(true, Ordering::Release);
        assert_eq!(check(), LocalState::Pending);
    }

    #[test]
    fn missing_busy_or_stale_local_proof_is_not_clean() {
        let source = Source::new();
        let scope = scope();
        let data = source.data.path();
        let (_, files) = source.authorization.file_context();
        let check = || probe(data, scope, &source.authorization);
        assert!(check().is_err());
        integrate(&source, scope);
        assert!(check().is_err());
        files.close_ready.store(true, Ordering::Release);
        let cursor = Store::acquire(data, scope).unwrap();
        assert!(check().is_err());
        drop(cursor);

        let note = source.root.path().join("Garden.md");
        fs::write(&note, "Unobserved edit").unwrap();
        assert!(check().is_err());
        assert_eq!(fs::read_to_string(note).unwrap(), "Unobserved edit");
    }

    #[test]
    fn a_durable_pending_request_blocks_even_with_unchanged_files() {
        let source = Source::new();
        let scope = scope();
        let data = source.data.path();
        integrate(&source, scope);
        let intent = PendingMutation::new(
            scope.binding,
            MutationKey {
                action: 4,
                operation: [5; 32],
                service: scope.service,
                account: scope.account,
                copy: Some(scope.copy),
                device: scope.device,
            },
            vec![6],
        )
        .unwrap();
        MutationJournal::open(data, scope.binding)
            .unwrap()
            .prepare(&intent)
            .unwrap();
        let (_, files) = source.authorization.file_context();
        files.close_ready.store(true, Ordering::Release);
        assert_eq!(
            probe(data, scope, &source.authorization).unwrap(),
            LocalState::Pending
        );
    }

    #[test]
    fn unconfirmed_close_notification_cannot_reuse_a_quiet_ticket() {
        let old = Status {
            problem: None,
            binding_id: Uuid::new_v4(),
            phase: Phase::Quiet,
            reason: None,
            conflict_notice_id: None,
            check_id: Some(12),
            last_integrated_at: Some(100),
            known_pending: false,
        };
        let blocked = close_status(old, Err(io::ErrorKind::WouldBlock.into()));
        assert_eq!(blocked.binding_id, old.binding_id);
        assert!(blocked.phase == Phase::Unavailable);
        assert!(blocked.known_pending);
        assert_eq!(blocked.check_id, None);
        assert_eq!(blocked.last_integrated_at, Some(100));
    }
}
