use std::{
    fmt, io,
    path::{Path, PathBuf},
};

use super::DecodedPack;

#[cfg(target_os = "macos")]
mod macos;

/// A private bare repository with verified ordinary Git objects and no populated
/// refs. Dropping this handle attempts to remove the stage. Its path must not
/// be used as a live repository or retained independently of this handle.
pub struct MaterializedPack {
    path: PathBuf,
    #[cfg(target_os = "macos")]
    stage: macos::Stage,
    #[cfg(target_os = "macos")]
    basis: Box<macos::Basis>,
}

impl MaterializedPack {
    pub fn path(&self) -> &Path {
        &self.path
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn remaining(
        &self,
        mut limits: super::PackPreflightLimits,
    ) -> io::Result<super::PackPreflightLimits> {
        limits.objects = limits
            .objects
            .checked_sub(self.basis.object_count())
            .ok_or(io::ErrorKind::InvalidData)?;
        limits.inflated_bytes = limits
            .inflated_bytes
            .checked_sub(self.basis.inflated_bytes())
            .ok_or(io::ErrorKind::InvalidData)?;
        Ok(limits)
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn extend(&mut self, packs: Vec<DecodedPack>, roots: &[[u8; 20]]) -> io::Result<()> {
        self.basis.extend(&self.stage, packs, roots)
    }
}

impl fmt::Debug for MaterializedPack {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("MaterializedPack")
            .finish_non_exhaustive()
    }
}

/// Verifies exactly the ordinary Git closure of the supplied commit IDs, then
/// writes canonical loose objects into a fresh private bare repository. Pass the
/// active and retained commit IDs of the authenticated manifest. This does not
/// verify Situate history records or retained ref semantics, or install refs.
/// `private_staging` must be a stable, app-owned, owner-only directory outside
/// Git metadata and Situate workspaces, dedicated to sync pack staging. Failed or
/// interrupted stages are removed before using its reserved repository path again.
/// The deadline is checked during work; it cannot interrupt a blocked filesystem call.
pub fn materialize_decoded_pack(
    pack: DecodedPack,
    roots: &[[u8; 20]],
    private_staging: &Path,
) -> io::Result<MaterializedPack> {
    materialize_decoded_packs(vec![pack], roots, private_staging)
}

pub(crate) fn materialize_decoded_packs(
    packs: Vec<DecodedPack>,
    roots: &[[u8; 20]],
    private_staging: &Path,
) -> io::Result<MaterializedPack> {
    #[cfg(target_os = "macos")]
    {
        macos::materialize(packs, roots, private_staging)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (packs, roots, private_staging);
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "Git pack materialization is unavailable on this platform",
        ))
    }
}
