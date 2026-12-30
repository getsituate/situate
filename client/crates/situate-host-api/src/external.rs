use std::{ffi::OsStr, io};

pub trait ExternalOpenHost {
    /// Hands an already validated absolute file path or web URL to the system.
    fn open(target: &OsStr) -> io::Result<()>;

    /// Shows the containing folder without launching the item.
    fn reveal(target: &std::path::Path) -> io::Result<()>;
}
