//! Compile-time selection for native platform operations.

#[cfg(any(target_os = "macos", target_os = "linux", windows))]
pub mod external;

pub use situate_host_api::device_secret::{DeviceSecretHost, Error as DeviceSecretError};
#[cfg(windows)]
pub use situate_host_api::pack_worker::PackWorkerHost;
#[cfg(target_vendor = "apple")]
pub use situate_host_macos::device_secret::Host as DeviceSecrets;
#[cfg(windows)]
pub use situate_host_windows::device_secret::Host as DeviceSecrets;
#[cfg(windows)]
pub use situate_host_windows::process::pack_worker::Host as PackWorker;

#[cfg(any(target_vendor = "apple", windows))]
pub use situate_host_api::sync_storage::SyncStorageHost;
#[cfg(target_os = "ios")]
pub use situate_host_macos::capture_device_family;
#[cfg(target_os = "macos")]
pub use situate_host_macos::wake::observe_wake;
#[cfg(target_vendor = "apple")]
pub use situate_host_macos::{hostname, sync_storage::Host as SyncStorage};
#[cfg(windows)]
pub use situate_host_windows::{hostname, sync_storage::Host as SyncStorage, wake::observe_wake};

#[cfg(target_vendor = "apple")]
pub use situate_host_macos::fs;
#[cfg(all(unix, not(target_vendor = "apple")))]
pub use situate_host_posix::fs;
#[cfg(all(unix, feature = "test-support"))]
pub use situate_host_posix::test_support as unix_test_support;
#[cfg(windows)]
pub use situate_host_windows::fs;
#[cfg(all(windows, feature = "test-support"))]
pub use situate_host_windows::test_support as windows_test_support;
