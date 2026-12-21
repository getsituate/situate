use super::{
    Snapshot, Updates, diagnostics,
    native::{self, Native},
    policy::Phase,
};
use crate::lifecycle::Quit;
use std::{
    collections::HashSet,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tauri::{Emitter, Manager};
use tokio::sync::mpsc;

// Ordinary quit only asks windows with workspace sessions to save. Before replacing
// the application, also require a live response from every other window.
struct Probe {
    token: String,
    replies: mpsc::Sender<(String, bool)>,
    invalidated: AtomicBool,
}

pub(super) fn acknowledge(app: &tauri::AppHandle, window: &str, token: &str, ready: bool) {
    if let Some(probe) = app.try_state::<Probe>()
        && probe.token == token
    {
        let _ = probe.replies.try_send((window.to_owned(), ready));
    }
}

pub(super) fn window_changed(app: &tauri::AppHandle) {
    if let Some(probe) = app.try_state::<Probe>() {
        probe.invalidated.store(true, Ordering::Release);
    }
}

#[cfg(target_os = "macos")]
pub(crate) fn observe_shutdown(app: &tauri::AppHandle) -> impl Drop + use<> {
    use objc2::{rc::Retained, runtime::ProtocolObject};
    use objc2_app_kit::{NSWorkspace, NSWorkspaceWillPowerOffNotification};
    use objc2_foundation::NSObjectProtocol;

    struct Observer(Retained<ProtocolObject<dyn NSObjectProtocol>>);
    impl Drop for Observer {
        fn drop(&mut self) {
            unsafe {
                NSWorkspace::sharedWorkspace()
                    .notificationCenter()
                    .removeObserver(self.0.as_ref())
            };
        }
    }

    let app = app.clone();
    let shutdown = block2::RcBlock::new(move |_| {
        app.state::<Updates>()
            .shutting_down
            .store(true, Ordering::Release);
    });
    // The workspace center retains the block until the run loop returns.
    Observer(unsafe {
        NSWorkspace::sharedWorkspace()
            .notificationCenter()
            .addObserverForName_object_queue_usingBlock(
                Some(NSWorkspaceWillPowerOffNotification),
                None,
                None,
                &shutdown,
            )
    })
}

pub(super) fn shutting_down(app: &tauri::AppHandle) -> bool {
    #[cfg(target_os = "macos")]
    return app.state::<Updates>().shutting_down.load(Ordering::Acquire);
    #[cfg(windows)]
    {
        let _ = app;
        situate_host_windows::updater::shutting_down()
    }
}

pub(super) fn candidate(snapshot: &Snapshot) -> Option<String> {
    if snapshot.supported
        && snapshot.preference_confirmed
        && snapshot.automatic_install
        && matches!(snapshot.phase, Phase::Ready)
        && snapshot.error.is_none()
        && !snapshot.running_actions
    {
        snapshot.artifact_id.clone()
    } else {
        None
    }
}

pub(crate) fn install_on_quit(app: &tauri::AppHandle) -> bool {
    let Ok(owner) = native::service(app) else {
        return false;
    };
    let state = app.state::<Updates>();
    let Some(id) = state
        .snapshot
        .lock()
        .ok()
        .and_then(|snapshot| candidate(&snapshot))
    else {
        return false;
    };
    if shutting_down(app)
        || owner.disabled.load(Ordering::Acquire)
        || !owner.cache.may_attempt(&id)
        || owner.working.swap(true, Ordering::AcqRel)
    {
        return false;
    }
    app.state::<Quit>()
        .installing_on_quit
        .store(true, Ordering::Release);
    let handle = app.clone();
    tauri::async_runtime::spawn(async move {
        let app = handle.clone();
        let result =
            tauri::async_runtime::spawn(async move { try_install(app, owner, id).await }).await;
        if !matches!(result, Ok(true)) {
            diagnostics::record(&handle, "install_finished", Some("cancelled"), false);
        }
        crate::workspaces::exiting(&handle);
        handle
            .state::<Quit>()
            .installing_on_quit
            .store(false, Ordering::Release);
        handle.exit(0);
    });
    true
}

async fn all_ready(
    mut waiting: HashSet<String>,
    mut replies: mpsc::Receiver<(String, bool)>,
) -> bool {
    while !waiting.is_empty() {
        let Some((window, ready)) = replies.recv().await else {
            return false;
        };
        if !ready {
            return false;
        }
        waiting.remove(&window);
    }
    true
}

async fn try_install(app: tauri::AppHandle, owner: Arc<Native>, id: String) -> bool {
    let windows: HashSet<_> = app.webview_windows().into_keys().collect();
    if windows
        .iter()
        .any(|label| crate::dictation::active_window(&app, label))
    {
        return false;
    }
    let handle = app.clone();
    let sealed = tauri::async_runtime::spawn_blocking(move || {
        crate::workspaces::with_idle_update_sessions(&handle, || {
            handle
                .state::<Updates>()
                .preparation
                .sealed
                .store(true, Ordering::Release);
        })
    })
    .await;
    if !matches!(sealed, Ok(true)) {
        return false;
    }
    let token = uuid::Uuid::new_v4().to_string();
    let (replies, receiver) = mpsc::channel(windows.len().max(1));
    if !app.manage(Probe {
        token: token.clone(),
        replies,
        invalidated: AtomicBool::new(false),
    }) || app.emit("updates-quit-probe", token).is_err()
    {
        return false;
    }
    diagnostics::record(&app, "prepare_started", None, false);
    // A slow feed or unresponsive window must not hold an approved quit open.
    let ready = tokio::time::timeout(Duration::from_secs(2), async {
        if !all_ready(windows.clone(), receiver).await {
            return false;
        }
        let owners = app.state::<crate::ai::conversations::Conversations>();
        let Ok(report) = owners.update_quiescence().await else {
            return false;
        };
        report.status == situate_agent::Quiescence::Idle
            && !report.awaiting_input
            && Native::still_offered(&app, &id).await
    })
    .await;
    if !matches!(ready, Ok(true)) {
        return false;
    }
    tauri::async_runtime::spawn_blocking(move || {
        if app.webview_windows().into_keys().collect::<HashSet<_>>() != windows
            || windows
                .iter()
                .any(|label| crate::dictation::active_window(&app, label))
            || !can_replace(&app)
        {
            return false;
        }
        diagnostics::record(&app, "prepare_finished", None, false);
        owner.replace_on_quit(&app, &id)
    })
    .await
    .unwrap_or(false)
}

pub(super) fn can_replace(app: &tauri::AppHandle) -> bool {
    !shutting_down(app)
        && !app.state::<Probe>().invalidated.load(Ordering::Acquire)
        && native::service(app).is_ok_and(|owner| owner.cache.automatic_install() == Ok(true))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_ready_direct_package_with_automatic_install_enabled_can_run_on_quit() {
        let updates = Updates::new("1.0.0".into());
        let mut snapshot = updates.snapshot.into_inner().unwrap();
        snapshot.supported = true;
        snapshot.phase = Phase::Ready;
        snapshot.artifact_id = Some("verified".into());
        assert_eq!(candidate(&snapshot).as_deref(), Some("verified"));
        snapshot.automatic_install = false;
        assert!(candidate(&snapshot).is_none());
        snapshot.automatic_install = true;
        snapshot.running_actions = true;
        assert!(candidate(&snapshot).is_none());
        snapshot.running_actions = false;
        snapshot.supported = false;
        assert!(candidate(&snapshot).is_none());
        snapshot.supported = true;
        for phase in [
            Phase::Downloading,
            Phase::RecoveryRequired,
            Phase::InstallFailed,
        ] {
            snapshot.phase = phase;
            assert!(candidate(&snapshot).is_none());
        }
    }

    #[tokio::test]
    async fn every_window_must_agree_and_an_unresponsive_window_does_not_count() {
        for (second, expected) in [(Some(true), true), (Some(false), false), (None, false)] {
            let (send, receive) = mpsc::channel(3);
            send.try_send(("main".into(), true)).unwrap();
            send.try_send(("main".into(), true)).unwrap();
            if let Some(ready) = second {
                send.try_send(("workspace-1".into(), ready)).unwrap();
            }
            drop(send);
            let labels = HashSet::from(["main".into(), "workspace-1".into()]);
            assert_eq!(all_ready(labels, receive).await, expected);
        }
    }
}
