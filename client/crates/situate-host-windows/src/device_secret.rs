use situate_host_api::device_secret::{DeviceSecretHost, Error};
use windows_sys::Win32::{
    Foundation::{ERROR_ACCESS_DENIED, ERROR_NO_SUCH_LOGON_SESSION, ERROR_NOT_FOUND, GetLastError},
    Security::Credentials::*,
};

fn target(service: &str, account: &str) -> Vec<u16> {
    #[cfg(any(test, feature = "test-support"))]
    let service = &crate::test_support::credential_service(service);
    format!("{service}:{account}")
        .encode_utf16()
        .chain(Some(0))
        .collect()
}

fn error() -> Error {
    match unsafe { GetLastError() } {
        ERROR_NOT_FOUND => Error::Missing,
        ERROR_NO_SUCH_LOGON_SESSION => Error::Unavailable,
        ERROR_ACCESS_DENIED => Error::Locked,
        _ => Error::Failed,
    }
}

pub struct Host;

impl DeviceSecretHost for Host {
    fn get(service: &str, account: &str) -> Result<Vec<u8>, Error> {
        let mut credential = std::ptr::null_mut();
        if unsafe {
            CredReadW(
                target(service, account).as_ptr(),
                CRED_TYPE_GENERIC,
                0,
                &mut credential,
            )
        } == 0
        {
            return Err(error());
        }
        unsafe {
            let result = if (*credential).CredentialBlobSize == 32
                && !(*credential).CredentialBlob.is_null()
            {
                Ok(std::slice::from_raw_parts((*credential).CredentialBlob, 32).to_vec())
            } else {
                Err(Error::Invalid)
            };
            CredFree(credential.cast());
            result
        }
    }

    fn set(service: &str, account: &str, key: &[u8; 32]) -> Result<(), Error> {
        let mut name = target(service, account);
        let credential = CREDENTIALW {
            Type: CRED_TYPE_GENERIC,
            TargetName: name.as_mut_ptr(),
            CredentialBlobSize: key.len() as u32,
            CredentialBlob: key.as_ptr() as *mut u8,
            // Persistence is local to this computer; Credential Manager still scopes access to the current user.
            Persist: CRED_PERSIST_LOCAL_MACHINE,
            ..unsafe { std::mem::zeroed() }
        };
        if unsafe { CredWriteW(&credential, 0) } == 0 {
            Err(error())
        } else {
            Ok(())
        }
    }

    fn delete(service: &str, account: &str) -> Result<(), Error> {
        if unsafe { CredDeleteW(target(service, account).as_ptr(), CRED_TYPE_GENERIC, 0) } != 0 {
            return Ok(());
        }
        let error = error();
        if error == Error::Missing {
            Ok(())
        } else {
            Err(error)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SERVICE: &str = "dev.situate.native-test.v1";

    struct OwnedCredential(String);

    impl Drop for OwnedCredential {
        fn drop(&mut self) {
            let _ = Host::delete(SERVICE, &self.0);
        }
    }

    #[test]
    fn credential_manager_round_trip() {
        let account = format!("native-test:{}", uuid::Uuid::new_v4());
        assert_eq!(Host::get(SERVICE, &account), Err(Error::Missing));
        let owned = OwnedCredential(account);
        let key = std::array::from_fn::<_, 32, _>(|i| (i * 7) as u8);
        Host::set(SERVICE, &owned.0, &key).expect("write the isolated test credential");
        assert!(Host::get(SERVICE, &owned.0).is_ok_and(|value| value == key));
        Host::delete(SERVICE, &owned.0).expect("remove the isolated test credential");
        assert_eq!(Host::get(SERVICE, &owned.0), Err(Error::Missing));
    }
}
