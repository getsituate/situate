#[cfg(windows)]
pub mod device_secret;
#[cfg(windows)]
pub mod dictation;
#[cfg(windows)]
pub mod external;
#[cfg(windows)]
pub mod fs;
#[cfg(windows)]
pub mod process;
#[cfg(windows)]
pub mod sync_storage;
#[cfg(windows)]
pub mod wake;

#[cfg(windows)]
pub fn hostname() -> Option<String> {
    use windows_sys::Win32::System::SystemInformation::{
        ComputerNameDnsHostname, GetComputerNameExW,
    };

    let mut buffer = [0u16; 256];
    let mut length = buffer.len() as u32;
    if unsafe { GetComputerNameExW(ComputerNameDnsHostname, buffer.as_mut_ptr(), &mut length) } == 0
    {
        return None;
    }
    String::from_utf16(buffer.get(..length as usize)?).ok()
}
#[cfg(all(windows, any(test, feature = "test-support")))]
pub mod test_support;
#[cfg(windows)]
pub mod updater;
