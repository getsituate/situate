use security_framework::passwords::{
    PasswordOptions, delete_generic_password_options, generic_password,
    set_generic_password_options,
};
use situate_host_api::device_secret::{DeviceSecretHost, Error};

fn options(service: &str, account: &str) -> PasswordOptions {
    let mut options = PasswordOptions::new_generic_password(service, account);
    options.set_access_synchronized(Some(false));
    options
}

pub fn error(error: security_framework::base::Error) -> Error {
    match error.code() {
        -25300 => Error::Missing,
        -25308 | -25293 => Error::Locked,
        -25291 => Error::Unavailable,
        _ => Error::Failed,
    }
}

pub struct Host;

impl DeviceSecretHost for Host {
    fn get(service: &str, account: &str) -> Result<Vec<u8>, Error> {
        generic_password(options(service, account)).map_err(error)
    }

    fn set(service: &str, account: &str, key: &[u8; 32]) -> Result<(), Error> {
        let options = options(service, account);
        #[cfg(target_os = "ios")]
        let options = {
            use security_framework::access_control::{ProtectionMode, SecAccessControl};
            // Excluding iCloud Keychain alone still permits transfer via encrypted backups.
            let mut options = options;
            options.set_access_control(
                SecAccessControl::create_with_protection(
                    Some(ProtectionMode::AccessibleAfterFirstUnlockThisDeviceOnly),
                    0,
                )
                .map_err(error)?,
            );
            options
        };
        set_generic_password_options(key, options).map_err(error)
    }

    fn delete(service: &str, account: &str) -> Result<(), Error> {
        match delete_generic_password_options(options(service, account)) {
            Ok(()) => Ok(()),
            Err(e) if e.code() == -25300 => Ok(()),
            Err(e) => Err(error(e)),
        }
    }
}
