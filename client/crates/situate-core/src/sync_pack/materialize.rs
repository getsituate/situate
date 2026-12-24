use std::{
    fmt, io,
    path::{Path, PathBuf},
};

use super::DecodedPack;

#[cfg(any(target_vendor = "apple", windows))]
mod staged;

/// A private bare repository with verified ordinary Git objects and no populated
/// refs. Dropping this handle attempts to remove the stage. Its path must not
/// be used as a live repository or retained independently of this handle.
pub struct MaterializedPack {
    path: PathBuf,
    #[cfg(any(target_vendor = "apple", windows))]
    stage: staged::Stage,
    #[cfg(any(target_vendor = "apple", windows))]
    basis: Box<staged::Basis>,
}

impl MaterializedPack {
    pub fn path(&self) -> &Path {
        &self.path
    }

    pub(crate) fn workspace_ranges(
        packs: Vec<situate_sync_protocol::AuthenticatedPack>,
        roots: &[[u8; 20]],
        limits: super::PackPreflightLimits,
        private: &Path,
    ) -> io::Result<Self> {
        #[cfg(any(target_vendor = "apple", windows))]
        {
            let mut stage = staged::empty(private, super::WORKSPACE_STORAGE_BYTES)?;
            stage.extend_ranges(packs, roots, limits)?;
            Ok(stage)
        }
        #[cfg(not(any(target_vendor = "apple", windows)))]
        {
            let _ = (packs, roots, limits, private);
            Err(io::ErrorKind::Unsupported.into())
        }
    }

    #[cfg(any(target_vendor = "apple", windows))]
    pub(crate) fn extend_ranges(
        &mut self,
        packs: Vec<situate_sync_protocol::AuthenticatedPack>,
        roots: &[[u8; 20]],
        limits: super::PackPreflightLimits,
    ) -> io::Result<()> {
        self.basis.receive_ranges(&self.stage, packs, roots, limits)
    }

    #[cfg(any(target_vendor = "apple", windows))]
    pub(crate) fn check_workspace(&self) -> io::Result<()> {
        self.basis.check_workspace(&self.stage)
    }

    pub(super) fn verified_graph(&self) -> io::Result<&super::graph::VerifiedGraph> {
        #[cfg(any(target_vendor = "apple", windows))]
        {
            Ok(&self.basis.graph)
        }
        #[cfg(not(any(target_vendor = "apple", windows)))]
        {
            Err(io::ErrorKind::Unsupported.into())
        }
    }
}

#[cfg(all(test, any(target_os = "macos", windows)))]
#[test]
fn live_stage_excludes_competitors_and_reopens_after_cleanup() {
    use situate_host::{SyncStorage, SyncStorageHost};

    let root = tempfile::tempdir().unwrap();
    let private = root.path().join("private");
    SyncStorage::create_directory(&private).unwrap();
    let stage = staged::empty(&private, 4096).unwrap();
    assert!(staged::empty(&private, 4096).is_err());
    stage.check_workspace().unwrap();
    let alias = private.join("alias");
    std::fs::hard_link(stage.path().join("config"), &alias).unwrap();
    assert!(stage.check_workspace().is_err());
    let path = stage.path().to_owned();
    drop(stage);
    assert!(!path.exists());
    staged::empty(&private, 4096)
        .unwrap()
        .check_workspace()
        .unwrap();
}

impl fmt::Debug for MaterializedPack {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("MaterializedPack")
            .finish_non_exhaustive()
    }
}

/// Verifies exactly the ordinary Git closure of the supplied commit IDs, then
/// writes a locally encoded pack and index into a fresh private bare repository. Pass the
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
    #[cfg(any(target_vendor = "apple", windows))]
    {
        staged::materialize(pack, roots, private_staging)
    }
    #[cfg(not(any(target_vendor = "apple", windows)))]
    {
        let _ = (pack, roots, private_staging);
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "Git pack materialization is unavailable on this platform",
        ))
    }
}
