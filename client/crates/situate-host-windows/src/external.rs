use situate_host_api::external::ExternalOpenHost;
use std::{ffi::OsStr, io, os::windows::ffi::OsStrExt, path::Path};
use windows_sys::Win32::{
    System::Com::{
        COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize,
    },
    UI::{
        Shell::{ILCreateFromPathW, ILFree, SHOpenFolderAndSelectItems, ShellExecuteW},
        WindowsAndMessaging::SW_SHOWNORMAL,
    },
};

pub struct Host;

fn with_shell(target: &OsStr, action: impl FnOnce(*const u16) -> io::Result<()>) -> io::Result<()> {
    let mut target: Vec<u16> = target.encode_wide().collect();
    if target.is_empty() || target.contains(&0) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Invalid shell target",
        ));
    }
    target.push(0);
    unsafe {
        let initialized = CoInitializeEx(
            std::ptr::null(),
            (COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) as u32,
        );
        if initialized < 0 {
            return Err(io::Error::other(format!(
                "CoInitializeEx failed: {initialized:#x}"
            )));
        }
        let result = action(target.as_ptr());
        CoUninitialize();
        result
    }
}

impl ExternalOpenHost for Host {
    fn reveal(target: &Path) -> io::Result<()> {
        with_shell(crate::fs::display_path(target).as_os_str(), |path| unsafe {
            let item = ILCreateFromPathW(path);
            if item.is_null() {
                return Err(io::ErrorKind::NotFound.into());
            }
            // With no children, Explorer selects the item in its parent folder.
            let result = SHOpenFolderAndSelectItems(item, 0, std::ptr::null(), 0);
            ILFree(item);
            if result < 0 {
                return Err(io::Error::other(format!(
                    "SHOpenFolderAndSelectItems failed: {result:#x}"
                )));
            }
            Ok(())
        })
    }

    fn open(target: &OsStr) -> io::Result<()> {
        let verb = [b'o' as u16, b'p' as u16, b'e' as u16, b'n' as u16, 0];
        with_shell(target, |path| {
            let result = unsafe {
                ShellExecuteW(
                    std::ptr::null_mut(),
                    verb.as_ptr(),
                    path,
                    std::ptr::null(),
                    std::ptr::null(),
                    SW_SHOWNORMAL,
                ) as isize
            };
            if result > 32 {
                Ok(())
            } else {
                Err(io::Error::other(format!("ShellExecuteW failed: {result}")))
            }
        })
    }
}
