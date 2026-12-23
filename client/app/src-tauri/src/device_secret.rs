use zeroize::Zeroizing;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Error {
    Missing,
    Locked,
    Unavailable,
    Failed,
    Invalid,
}

#[derive(Clone, Copy)]
pub(crate) struct Store {
    service: &'static str,
    #[cfg(target_os = "linux")]
    label: &'static str,
}

impl Store {
    pub(crate) const fn new(service: &'static str, _label: &'static str) -> Self {
        Self {
            service,
            #[cfg(target_os = "linux")]
            label: _label,
        }
    }

    pub(crate) fn get(self, account: &str) -> Result<[u8; 32], Error> {
        Zeroizing::new(os::get(self.service, account)?)
            .as_slice()
            .try_into()
            .map_err(|_| Error::Invalid)
    }

    pub(crate) fn set(self, account: &str, key: &[u8; 32]) -> Result<(), Error> {
        #[cfg(target_os = "linux")]
        return os::set(self.service, self.label, account, key);
        #[cfg(not(target_os = "linux"))]
        os::set(self.service, account, key)
    }

    pub(crate) fn delete(self, account: &str) -> Result<(), Error> {
        os::delete(self.service, account)
    }

    pub(crate) fn available(self) -> Result<(), Error> {
        #[cfg(target_os = "linux")]
        return os::available();
        #[cfg(not(target_os = "linux"))]
        match os::get(self.service, "availability-probe") {
            Ok(_) | Err(Error::Missing) => Ok(()),
            Err(error) => Err(error),
        }
    }
}

#[cfg(target_vendor = "apple")]
mod os {
    use super::*;
    use security_framework::passwords::{
        PasswordOptions, delete_generic_password_options, generic_password,
        set_generic_password_options,
    };
    fn options(service: &str, account: &str) -> PasswordOptions {
        let mut options = PasswordOptions::new_generic_password(service, account);
        options.set_access_synchronized(Some(false));
        options
    }
    fn error(error: security_framework::base::Error) -> Error {
        match error.code() {
            -25300 => Error::Missing,
            -25308 | -25293 => Error::Locked,
            -25291 => Error::Unavailable,
            _ => Error::Failed,
        }
    }
    pub(super) fn get(service: &str, account: &str) -> Result<Vec<u8>, Error> {
        #[cfg(all(feature = "native-smoke", target_os = "macos"))]
        if let Some(result) = crate::native_smoke::sync::with_vault(|vault| {
            vault
                .find_generic_password(service, account)
                .map(|(password, _)| password.to_vec())
                .map_err(error)
        }) {
            return result;
        }
        generic_password(options(service, account)).map_err(error)
    }
    pub(super) fn set(service: &str, account: &str, key: &[u8]) -> Result<(), Error> {
        #[cfg(all(feature = "native-smoke", target_os = "macos"))]
        if let Some(result) = crate::native_smoke::sync::with_vault(|vault| {
            vault
                .set_generic_password(service, account, key)
                .map_err(error)
        }) {
            return result;
        }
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
    pub(super) fn delete(service: &str, account: &str) -> Result<(), Error> {
        #[cfg(all(feature = "native-smoke", target_os = "macos"))]
        if let Some(result) = crate::native_smoke::sync::with_vault(|vault| {
            match vault.find_generic_password(service, account).map_err(error) {
                Ok((_, item)) => item.delete(),
                Err(Error::Missing) => return Ok(()),
                Err(error) => return Err(error),
            }
            match vault.find_generic_password(service, account).map_err(error) {
                Err(Error::Missing) => Ok(()),
                _ => Err(Error::Failed),
            }
        }) {
            return result;
        }
        match delete_generic_password_options(options(service, account)) {
            Ok(()) => Ok(()),
            Err(e) if e.code() == -25300 => Ok(()),
            Err(e) => Err(error(e)),
        }
    }
}

#[cfg(target_os = "linux")]
mod os {
    use super::*;
    use secret_service::{EncryptionType, blocking::SecretService};
    use std::collections::HashMap;
    fn service() -> Result<SecretService<'static>, Error> {
        SecretService::connect(EncryptionType::Dh).map_err(|_| Error::Unavailable)
    }
    fn collection<'a>(
        service: &'a SecretService<'a>,
    ) -> Result<secret_service::blocking::Collection<'a>, Error> {
        let collection = service
            .get_default_collection()
            .map_err(|_| Error::Unavailable)?;
        if collection.is_locked().map_err(|_| Error::Failed)? {
            return Err(Error::Locked);
        }
        Ok(collection)
    }
    fn attributes<'a>(service: &'a str, account: &'a str) -> HashMap<&'a str, &'a str> {
        HashMap::from([("service", service), ("account", account)])
    }
    pub(super) fn available() -> Result<(), Error> {
        let service = service()?;
        collection(&service)?;
        Ok(())
    }
    pub(super) fn get(namespace: &str, account: &str) -> Result<Vec<u8>, Error> {
        let service = service()?;
        let collection = collection(&service)?;
        let items = collection
            .search_items(attributes(namespace, account))
            .map_err(|_| Error::Failed)?;
        if items.len() > 1 {
            return Err(Error::Invalid);
        }
        let item = items.first().ok_or(Error::Missing)?;
        if item.is_locked().map_err(|_| Error::Failed)? {
            return Err(Error::Locked);
        }
        item.get_secret().map_err(|_| Error::Failed)
    }
    pub(super) fn set(
        namespace: &str,
        label: &str,
        account: &str,
        key: &[u8],
    ) -> Result<(), Error> {
        let service = service()?;
        collection(&service)?
            .create_item(
                label,
                attributes(namespace, account),
                key,
                true,
                "application/octet-stream",
            )
            .map_err(|_| Error::Failed)?;
        Ok(())
    }
    pub(super) fn delete(namespace: &str, account: &str) -> Result<(), Error> {
        let service = service()?;
        let collection = collection(&service)?;
        let items = collection
            .search_items(attributes(namespace, account))
            .map_err(|_| Error::Failed)?;
        for item in &items {
            if item.is_locked().map_err(|_| Error::Failed)? {
                return Err(Error::Locked);
            }
        }
        for item in items {
            item.delete().map_err(|_| Error::Failed)?;
        }
        Ok(())
    }
}

#[cfg(target_os = "windows")]
#[path = "device_secret/windows.rs"]
mod os;
