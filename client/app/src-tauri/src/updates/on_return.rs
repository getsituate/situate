use super::{
    Updates, automatic, diagnostics,
    install::Staged,
    native::{self, Native},
};
use std::{
    collections::HashSet,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, AtomicUsize, Ordering},
    },
    time::{Duration, Instant, SystemTime},
};
use tauri::{AppHandle, Emitter, Manager};
use tokio::sync::Notify;

const IDLE: Duration = Duration::from_secs(15 * 60);
const PREPARATION: Duration = Duration::from_secs(2);

#[derive(Default)]
pub(super) struct Monitor {
    generation: AtomicU64,
    files: AtomicUsize,
    windows: Mutex<HashSet<String>>,
    interval: Mutex<Interval>,
    staged: Mutex<Option<Arc<Staged>>>,
    failed_stage: Mutex<Option<String>>,
}

#[derive(Default)]
struct Interval {
    seen_foreground: bool,
    away: Option<(Instant, SystemTime, u64)>,
    switch: Option<(Instant, u64)>,
}

impl Interval {
    // The existing updater samples every five seconds. Never infer continuous
    // inactivity across sleep, a clock change or a stalled observer.
    fn continuous(&self, wall: SystemTime, generation: u64) -> bool {
        self.away.is_some_and(|(_, last, previous)| {
            previous == generation
                && wall
                    .duration_since(last)
                    .is_ok_and(|gap| gap <= Duration::from_secs(12))
        })
    }

    fn observe(&mut self, now: Instant, wall: SystemTime, generation: u64, idle: bool) {
        if !self.seen_foreground || !idle {
            self.away = None;
        } else if self.continuous(wall, generation) {
            self.away.as_mut().unwrap().1 = wall;
        } else {
            self.away = Some((now, wall, generation));
        }
    }

    fn switching(&self, now: Instant, generation: u64) -> bool {
        self.switch.is_some_and(|(last, seen)| {
            generation == seen && now.saturating_duration_since(last) < Duration::from_millis(400)
        })
    }

    fn activate(&mut self, now: Instant, wall: SystemTime, generation: u64) -> bool {
        self.seen_foreground = true;
        let eligible = self.continuous(wall, generation)
            && self
                .away
                .is_some_and(|(start, _, _)| now.duration_since(start) >= IDLE);
        self.away = None;
        eligible
    }
}

struct FileActivity<'a>(&'a Monitor);
impl Drop for FileActivity<'_> {
    fn drop(&mut self) {
        self.0.interrupt();
        self.0.files.fetch_sub(1, Ordering::Release);
    }
}

impl Monitor {
    pub(super) fn file_activity(&self) -> impl Drop + '_ {
        self.files.fetch_add(1, Ordering::AcqRel);
        self.interrupt();
        FileActivity(self)
    }

    pub(super) fn interrupt(&self) {
        self.generation.fetch_add(1, Ordering::AcqRel);
    }
    pub(super) fn forget(&self, label: &str) {
        self.report(label, false);
    }
    pub(super) fn report(&self, label: &str, idle: bool) {
        if let Ok(mut windows) = self.windows.lock() {
            if idle {
                windows.insert(label.to_owned());
            } else {
                windows.remove(label);
            }
        }
        self.interrupt();
    }
    fn windows_idle(&self, app: &AppHandle) -> bool {
        if self.files.load(Ordering::Acquire) != 0 {
            return false;
        }
        let windows = app.webview_windows();
        !windows.is_empty()
            && self.windows.lock().is_ok_and(|ready| {
                ready.len() == windows.len()
                    && windows.keys().all(|label| {
                        ready.contains(label) && !crate::dictation::active_window(app, label)
                    })
            })
    }
}

#[cfg(target_os = "macos")]
fn foreground() -> Option<bool> {
    objc2_app_kit::NSWorkspace::sharedWorkspace()
        .frontmostApplication()
        .map(|app| app.processIdentifier() == std::process::id() as i32)
}
#[cfg(target_os = "macos")]
fn switch_shortcut_down() -> bool {
    use objc2_core_graphics::{CGEventFlags, CGEventSource, CGEventSourceStateID};
    const TAB: u16 = 48;
    let session = CGEventSourceStateID::CombinedSessionState;
    CGEventSource::flags_state(session).contains(CGEventFlags::MaskCommand)
        && CGEventSource::key_state(session, TAB)
}

#[cfg(target_os = "macos")]
fn activating_click() -> bool {
    use objc2_app_kit::{NSApplication, NSEvent, NSWindow};
    let Some(main) = objc2::MainThreadMarker::new() else {
        return false;
    };
    NSEvent::pressedMouseButtons() & 1 != 0
        && NSApplication::sharedApplication(main)
            .keyWindow()
            .is_some_and(|window| {
                window.windowNumber()
                    == NSWindow::windowNumberAtPoint_belowWindowWithWindowNumber(
                        NSEvent::mouseLocation(),
                        0,
                        main,
                    )
            })
}

#[cfg(windows)]
use situate_host_windows::updater::{activating_click, foreground, switch_shortcut_down};

// The switch shortcut is normally released before the app receives focus.
// Only check that chord while a prepared package is close to an eligible return.
pub(super) async fn wait_for_observation(app: &AppHandle) {
    let period = Duration::from_secs(5);
    let next = tokio::time::Instant::now() + period;
    let state = app.state::<Updates>();
    let monitor = &state.returns;
    let generation = monitor.generation.load(Ordering::Acquire);
    let armed = monitor.interval.lock().is_ok_and(|interval| {
        interval
            .away
            .is_some_and(|(start, _, seen)| seen == generation && start.elapsed() >= IDLE - period)
    }) && monitor.staged.lock().is_ok_and(|staged| staged.is_some());
    if armed {
        while tokio::time::Instant::now() < next
            && generation == monitor.generation.load(Ordering::Acquire)
        {
            if switch_shortcut_down()
                && let Ok(mut interval) = monitor.interval.lock()
            {
                interval.switch = Some((Instant::now(), generation));
            }
            tokio::time::sleep(Duration::from_millis(40)).await;
        }
    }
    tokio::time::sleep_until(next).await;
}

async fn agents_idle(app: &AppHandle) -> bool {
    app.state::<crate::ai::conversations::Conversations>()
        .update_quiescence()
        .await
        .is_ok_and(|report| {
            report.status == situate_agent::Quiescence::Idle && !report.awaiting_input
        })
}

pub(super) async fn observe(app: &AppHandle, owner: &Arc<Native>) {
    let state = app.state::<Updates>();
    let monitor = &state.returns;
    let generation = monitor.generation.load(Ordering::Acquire);
    let Ok(snapshot) = state.snapshot.lock().map(|s| s.clone()) else {
        return;
    };
    let id = automatic::candidate(&snapshot);
    if let Ok(mut staged) = monitor.staged.lock()
        && staged.as_ref().is_some_and(|s| {
            Some(&s.id) != snapshot.artifact_id.as_ref() || !snapshot.automatic_install
        })
    {
        staged.take();
    }
    if !snapshot.preference_confirmed
        || !snapshot.automatic_install
        || owner.disabled.load(Ordering::Acquire)
    {
        return;
    }
    let background = foreground() == Some(false);
    let idle = background
        && !crate::lifecycle::quit_pending(app)
        && monitor.windows_idle(app)
        && !snapshot.running_actions
        && crate::plugin_host::idle_for_update(app)
        && crate::plugin_scheduling::idle(app)
        && matches!(
            tokio::time::timeout(Duration::from_secs(1), agents_idle(app)).await,
            Ok(true)
        );
    if let Ok(mut interval) = monitor.interval.lock() {
        interval.observe(Instant::now(), SystemTime::now(), generation, idle);
        // Keep a suspended Windows installer only near an eligible return.
        #[cfg(windows)]
        if !interval
            .away
            .is_some_and(|(start, _, _)| start.elapsed() >= IDLE - Duration::from_secs(60))
        {
            if let Ok(mut staged) = monitor.staged.lock() {
                staged.take();
            }
            return;
        }
    }
    let Some(id) = id else { return };
    if !idle
        || monitor
            .staged
            .lock()
            .is_ok_and(|s| s.as_ref().is_some_and(|s| s.id == id))
        || monitor
            .failed_stage
            .lock()
            .is_ok_and(|last| last.as_ref() == Some(&id))
        || !owner.cache.may_attempt(&id)
    {
        return;
    }
    let owner = owner.clone();
    let artifact = id.clone();
    match tauri::async_runtime::spawn_blocking(move || owner.stage_return(artifact)).await {
        Ok(Ok(package)) => {
            if let Ok(mut staged) = monitor.staged.lock() {
                *staged = Some(Arc::new(package));
            }
        }
        _ => {
            if let Ok(mut failed) = monitor.failed_stage.lock() {
                *failed = Some(id);
            }
            diagnostics::record(app, "install_validate", Some("package"), false);
        }
    }
}

pub(crate) fn focus_changed(window: &tauri::Window, focused: bool) {
    let app = window.app_handle();
    let Some(state) = app.try_state::<Updates>() else {
        return;
    };
    let monitor = &state.returns;
    let generation = monitor.generation.fetch_add(1, Ordering::AcqRel);
    let now = Instant::now();
    if !focused
        || !monitor.interval.lock().is_ok_and(|mut interval| {
            interval.activate(now, SystemTime::now(), generation)
                && (interval.switching(now, generation) || activating_click())
        })
    {
        return;
    }
    let change = Return {
        generation: generation.wrapping_add(1),
        window: window.label().to_owned(),
        deadline: now + PREPARATION,
    };
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let Ok(owner) = native::service(&app) else {
            return;
        };
        let staged = app
            .state::<Updates>()
            .returns
            .staged
            .lock()
            .ok()
            .and_then(|mut s| s.take());
        let Some(staged) = staged else { return };
        if owner.disabled.load(Ordering::Acquire) || owner.working.swap(true, Ordering::AcqRel) {
            return;
        }
        change.install(&app, &owner, staged).await;
        let quit = app.state::<Updates>().preparation.take_deferred_quit();
        owner.working.store(false, Ordering::Release);
        if quit {
            app.exit(0);
        }
    });
}

pub(super) struct Return {
    generation: u64,
    window: String,
    deadline: Instant,
}
impl Return {
    pub(super) fn current(&self, app: &AppHandle) -> bool {
        Instant::now() < self.deadline
            && !automatic::shutting_down(app)
            && foreground() == Some(true)
            && app
                .state::<Updates>()
                .returns
                .generation
                .load(Ordering::Acquire)
                == self.generation
    }
    pub(super) fn allowed(&self, app: &AppHandle, owner: &Native, id: &str) -> bool {
        let state = app.state::<Updates>();
        self.current(app)
            && !crate::lifecycle::ordinary_quit_pending(app)
            && state
                .snapshot
                .lock()
                .is_ok_and(|s| automatic::candidate(&s).as_deref() == Some(id))
            && owner.cache.automatic_install() == Ok(true)
            && owner.cache.may_attempt(id)
            && state.returns.windows_idle(app)
            && crate::workspaces::with_idle_update_sessions(app, || {})
            && app
                .get_webview_window(&self.window)
                .is_some_and(|w| matches!(w.is_focused(), Ok(true)))
            && crate::workspaces::restorable_windows_visible(app)
            && self.current(app)
    }
    async fn install(&self, app: &AppHandle, owner: &Arc<Native>, staged: Arc<Staged>) {
        let deadline = self.deadline.into();
        if !self.allowed(app, owner, &staged.id) {
            return;
        }
        // Both checks must finish before pausing any window. Dropping an
        // uncommitted target releases the bundle lock or discards the suspended installer.
        let handle = app.clone();
        let package = staged.clone();
        let service = owner.clone();
        let (target, offered) = tokio::join!(
            tauri::async_runtime::spawn_blocking(move || service.return_target(&handle, &package)),
            tokio::time::timeout_at(deadline, async {
                Native::still_offered(app, &staged.id).await && agents_idle(app).await
            })
        );
        let (Ok(Some(target)), Ok(true)) = (target, offered) else {
            return;
        };
        if !self.allowed(app, owner, &staged.id) {
            return;
        }
        let state = app.state::<Updates>();
        let prep = &state.preparation;
        let Ok(token) = prep.begin(app, super::lifecycle::Restart::OnReturn) else {
            return;
        };
        diagnostics::record(app, "prepare_started", None, false);
        let ready = tokio::time::timeout_at(deadline, async {
            if !self.current(app) {
                return Ok(false);
            }
            prep.notify(app, &token)?;
            while !prep.ready(&token)? {
                if !self.current(app) {
                    return Ok::<_, String>(false);
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            Ok(agents_idle(app).await
                && self.allowed(app, owner, &staged.id)
                && prep.seal_for_install(app, &token).is_ok())
        })
        .await;
        if !matches!(ready, Ok(Ok(true))) {
            let _ = prep.cancel(app, &token);
            return;
        }
        diagnostics::record(app, "prepare_finished", None, false);
        if owner.install_on_return(app, &token, &staged, target, self) {
            show_restart(app, &self.window, &token).await;
            diagnostics::record(app, "install_restart", None, false);
            #[cfg(target_os = "macos")]
            app.request_restart();
            #[cfg(windows)]
            app.exit(0);
        }
    }
}

struct RestartNotice {
    window: String,
    token: String,
    presented: Notify,
}

pub(super) fn presented<R: tauri::Runtime>(app: &AppHandle<R>, window: &str, token: &str) {
    if let Some(notice) = app.try_state::<RestartNotice>()
        && notice.window == window
        && notice.token == token
    {
        notice.presented.notify_one();
    }
}

async fn show_restart<R: tauri::Runtime>(app: &AppHandle<R>, window: &str, token: &str) {
    if !app.manage(RestartNotice {
        window: window.to_owned(),
        token: token.to_owned(),
        presented: Notify::new(),
    }) || app.emit_to(window, "updates-restarting", token).is_err()
    {
        return;
    }
    // A hidden or stalled webview may stop rendering. Installation is already committed.
    let notice = app.state::<RestartNotice>();
    let _ = tokio::time::timeout(Duration::from_millis(250), notice.presented.notified()).await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn only_the_returning_window_can_confirm_the_restart_notice() {
        use tauri::Listener;
        let app = tauri::test::mock_app();
        let create = |label| {
            tauri::WebviewWindowBuilder::new(&app, label, Default::default())
                .build()
                .unwrap()
        };
        let main = create("main");
        let other = create("workspace-2");
        let seen = Arc::new(Mutex::new(Vec::new()));
        for window in [main, other] {
            let label = window.label().to_owned();
            let seen = seen.clone();
            window.listen("updates-restarting", move |event| {
                let token: String = serde_json::from_str(event.payload()).unwrap();
                seen.lock().unwrap().push((label.clone(), token));
            });
        }
        let mut notice = std::pin::pin!(show_restart(app.handle(), "workspace-2", "return"));
        tokio::select! {
            biased;
            () = &mut notice => panic!("closed before notifying the window"),
            () = tokio::task::yield_now() => {}
        }
        assert_eq!(
            *seen.lock().unwrap(),
            [("workspace-2".to_owned(), "return".to_owned())]
        );
        presented(app.handle(), "main", "return");
        presented(app.handle(), "workspace-2", "stale");
        assert!(
            tokio::time::timeout(Duration::from_millis(1), &mut notice)
                .await
                .is_err()
        );
        presented(app.handle(), "workspace-2", "return");
        tokio::time::timeout(Duration::ZERO, notice).await.unwrap();
    }

    #[tokio::test(start_paused = true)]
    async fn a_missing_frame_does_not_prevent_a_committed_restart() {
        let app = tauri::test::mock_app();
        tokio::time::timeout(
            Duration::from_secs(1),
            show_restart(app.handle(), "main", "return"),
        )
        .await
        .unwrap();
    }

    fn away(seconds: u64) -> (Interval, Instant, SystemTime) {
        let start = Instant::now();
        let wall = SystemTime::now();
        let mut interval = Interval::default();
        assert!(!interval.activate(start, wall, 0));
        for n in (0..=seconds).step_by(5) {
            let time = Duration::from_secs(n);
            interval.observe(start + time, wall + time, 1, true);
        }
        let elapsed = Duration::from_secs(seconds);
        (interval, start + elapsed, wall + elapsed)
    }

    #[test]
    fn finishing_overlapping_file_operations_restarts_the_idle_interval() {
        let monitor = Monitor::default();
        let first = monitor.file_activity();
        let second = monitor.file_activity();
        drop(first);
        assert_eq!(monitor.files.load(Ordering::Acquire), 1);
        let mut interval = Interval::default();
        let now = Instant::now();
        let wall = SystemTime::now();
        let generation = || monitor.generation.load(Ordering::Acquire);
        interval.activate(now, wall, generation());
        interval.observe(now, wall, generation(), true);
        let elapsed = Duration::from_secs(5);
        drop(second);
        assert_eq!(monitor.files.load(Ordering::Acquire), 0);
        assert!(!interval.continuous(wall + elapsed, generation()));
    }

    #[test]
    fn only_the_first_return_after_fifteen_minutes_qualifies() {
        let (mut early, now, wall) = away(899);
        assert!(!early.activate(now, wall, 1));
        let (mut interval, now, wall) = away(900);
        assert!(interval.activate(now, wall, 1));
        assert!(!interval.activate(now, wall, 1));
    }

    #[test]
    fn incidental_focus_or_an_old_switch_does_not_count_as_a_keyboard_return() {
        let (mut interval, now, _) = away(900);
        assert!(!interval.switching(now, 1));
        interval.switch = Some((now, 1));
        assert!(interval.switching(now + Duration::from_millis(100), 1));
        assert!(!interval.switching(now, 2));
        assert!(!interval.switching(now + Duration::from_secs(1), 1));
    }

    #[test]
    fn startup_sleep_and_intervening_activity_do_not_qualify() {
        let (mut interval, now, wall) = away(1000);
        assert!(!Interval::default().activate(now, wall, 0));
        assert!(!interval.activate(now, wall + Duration::from_secs(60), 1));
        let (mut interval, now, wall) = away(900);
        assert!(!interval.activate(now, wall, 2));
        let (mut interval, now, wall) = away(900);
        interval.observe(now, wall, 1, false);
        interval.observe(now, wall, 1, true);
        assert!(!interval.activate(now, wall, 1));
    }
}
