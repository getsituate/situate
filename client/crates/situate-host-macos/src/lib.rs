#[cfg(target_vendor = "apple")]
pub mod device_secret;
#[cfg(any(target_os = "macos", target_os = "ios"))]
pub mod dictation;
#[cfg(target_os = "macos")]
pub mod external;
#[cfg(target_vendor = "apple")]
pub mod sync_storage;
#[cfg(target_os = "macos")]
pub mod wake;

#[cfg(target_os = "ios")]
static FAMILY: std::sync::OnceLock<&'static str> = std::sync::OnceLock::new();

// UIKit is main-thread only. Account and pairing requests run on worker threads.
#[cfg(target_os = "ios")]
pub fn capture_device_family() {
    use objc2_ui_kit::{UIDevice, UIUserInterfaceIdiom};
    if let Some(main) = objc2::MainThreadMarker::new() {
        let family = match UIDevice::currentDevice(main).userInterfaceIdiom() {
            UIUserInterfaceIdiom::Phone => "iPhone",
            UIUserInterfaceIdiom::Pad => "iPad",
            _ => "iOS",
        };
        let _ = FAMILY.set(family);
    }
}

#[cfg(target_os = "ios")]
pub fn hostname() -> Option<String> {
    Some(FAMILY.get().copied().unwrap_or("iOS").to_owned())
}

#[cfg(target_os = "macos")]
pub fn hostname() -> Option<String> {
    let mut buffer = [0; 256];
    if unsafe { libc::gethostname(buffer.as_mut_ptr().cast(), buffer.len()) } != 0 {
        return None;
    }
    let end = buffer.iter().position(|byte| *byte == 0)?;
    std::str::from_utf8(&buffer[..end]).ok().map(str::to_owned)
}
#[cfg(target_os = "macos")]
pub use situate_host_posix::process;
#[cfg(target_vendor = "apple")]
pub mod fs;
