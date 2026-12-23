#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Missing,
    Locked,
    Unavailable,
    Failed,
    Invalid,
}

/// OS credential storage scoped to the current user and device.
pub trait DeviceSecretHost {
    fn get(service: &str, account: &str) -> Result<Vec<u8>, Error>;
    fn set(service: &str, account: &str, key: &[u8; 32]) -> Result<(), Error>;
    fn delete(service: &str, account: &str) -> Result<(), Error>;
}
