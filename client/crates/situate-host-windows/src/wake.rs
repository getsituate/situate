use std::{
    ffi::c_void,
    io,
    ptr::null_mut,
    sync::{Arc, Mutex},
};

use windows_sys::Win32::{
    Foundation::ERROR_SUCCESS,
    System::Power::{
        DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS, HPOWERNOTIFY, PowerRegisterSuspendResumeNotification,
        PowerUnregisterSuspendResumeNotification,
    },
    UI::WindowsAndMessaging::{DEVICE_NOTIFY_CALLBACK, PBT_APMRESUMEAUTOMATIC},
};

type Callback = Arc<dyn Fn() + Send + Sync>;

// The power manager can call from another thread during shutdown. Never pass
// an application pointer through the native callback context.
static OBSERVER: Mutex<Option<Callback>> = Mutex::new(None);

struct Registration(HPOWERNOTIFY);

impl Drop for Registration {
    fn drop(&mut self) {
        unsafe { PowerUnregisterSuspendResumeNotification(self.0) };
        OBSERVER.lock().unwrap_or_else(|e| e.into_inner()).take();
    }
}

unsafe extern "system" fn notify(_: *const c_void, event: u32, _: *const c_void) -> u32 {
    if event == PBT_APMRESUMEAUTOMATIC {
        let _ = std::panic::catch_unwind(|| {
            let callback = OBSERVER.lock().unwrap_or_else(|e| e.into_inner()).clone();
            if let Some(callback) = callback {
                callback();
            }
        });
    }
    ERROR_SUCCESS
}

pub fn observe_wake(on_wake: impl Fn() + Send + Sync + 'static) -> io::Result<impl Drop> {
    {
        let mut observer = OBSERVER.lock().unwrap_or_else(|e| e.into_inner());
        if observer.is_some() {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        *observer = Some(Arc::new(on_wake));
    }
    let mut params = DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS {
        Callback: Some(notify),
        Context: null_mut(),
    };
    let mut handle = null_mut();
    let status = unsafe {
        PowerRegisterSuspendResumeNotification(
            DEVICE_NOTIFY_CALLBACK,
            (&raw mut params).cast(),
            &mut handle,
        )
    };
    if status != ERROR_SUCCESS {
        OBSERVER.lock().unwrap_or_else(|e| e.into_inner()).take();
        return Err(io::Error::from_raw_os_error(status as i32));
    }
    Ok(Registration(handle as HPOWERNOTIFY))
}

#[cfg(test)]
#[test]
fn resume_callbacks_end_when_the_registration_is_dropped() {
    use std::{
        ptr::null,
        sync::atomic::{AtomicUsize, Ordering},
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::PBT_APMSUSPEND;

    let calls = Arc::new(AtomicUsize::new(0));
    let observed = calls.clone();
    let registration = observe_wake(move || {
        observed.fetch_add(1, Ordering::SeqCst);
    })
    .unwrap();
    assert!(observe_wake(|| {}).is_err());
    let send = |event| unsafe { notify(null(), event, null()) };
    send(PBT_APMSUSPEND);
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    send(PBT_APMRESUMEAUTOMATIC);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    drop(registration);
    send(PBT_APMRESUMEAUTOMATIC);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}
