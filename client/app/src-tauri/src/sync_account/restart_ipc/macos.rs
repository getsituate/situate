use tauri::{Emitter, Manager};

use super::{Reply, Request};
use crate::{
    sync_account::{
        Service,
        setup::{
            exchange::{OpenSession, restart_rebind::RestartSource, runtime},
            product::Sessions,
        },
    },
    workspaces::{self, Workspaces},
};

const FAILED: &str = "syncSetup.prepareFailed";

pub(super) async fn dispatch<R: tauri::Runtime>(
    app: tauri::AppHandle<R>,
    window: &str,
    scope: &str,
    request: Request,
) -> Result<Reply, String> {
    let service = app.try_state::<Service>().ok_or(FAILED)?;
    let http = service
        .local_http()
        .filter(|http| http.is_https())
        .ok_or(FAILED)?;
    let data = app.path().app_local_data_dir().map_err(|_| FAILED)?;
    if !crate::sync_pilot::preference(&data, None).map_err(|_| FAILED)? {
        return Err(FAILED.into());
    }
    let authorization = workspaces::authorization_session(&app, window, scope)?;
    let workspaces = app.state::<Workspaces>();
    let quit = || {
        crate::lifecycle::quit_pending(&app) || crate::recovery::admission_held(&app, Some(scope))
    };
    let source = RestartSource::select(
        OpenSession {
            workspaces: &workspaces,
            window,
            authorization: &authorization,
            quit_pending: &quit,
        },
        &data,
        http.service_namespace(),
    )
    .map_err(|_| FAILED)?;
    let sessions = app.state::<Sessions>();
    let session = workspaces::with_authorized_control(&app, window, &authorization, || {
        sessions.select(scope)
    })?;
    if !crate::sync_pilot::preference(&data, None).map_err(|_| FAILED)? {
        return Err(FAILED.into());
    }
    let mut slot = session
        .restart
        .try_lock()
        .map_err(|_| "syncSetup.workspaceBusy")?;
    let email = request.email().map(str::to_owned);
    let records = || {
        let email = email.as_deref().ok_or(FAILED)?;
        service
            .records(source.data(), email)
            .map_err(|_| FAILED.into())
    };
    let reply = tokio::select! {
        biased;
        _ = session.stopped.cancelled() => Err(FAILED),
        reply = source.drive(records, &mut slot, request) => reply.map_err(|_| FAILED),
    }?;
    if let Reply::Rebound { successor } = reply {
        if let Some(email) = email.as_deref()
            && let Ok(copy) = situate_sync_protocol::UuidV4::from_bytes(*successor.as_bytes())
            && let Ok(account) = situate_sync_protocol::UuidV4::from_bytes(
                *source.source_pin().scope.account.as_bytes(),
            )
            && let Ok(device) = situate_sync_protocol::UuidV4::from_bytes(
                *source.source_pin().scope.device.as_bytes(),
            )
        {
            let scope = situate_sync_protocol::Scope {
                service: http.service_namespace(),
                account,
                copy,
            };
            let _ = runtime::remember_account(&app, source.data(), email, scope, device);
        }
        runtime::start(&app, window, scope);
        let _ = app.emit_to(window, "workspace-sync-published", scope);
    }
    Ok(reply)
}
