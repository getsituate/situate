use crate::{
    content::{Result, git_snapshot},
    sync_pack::{LocalPack, StagedPack, import_commits},
};
use git2::Oid;
use std::{io, path::Path};

pub const ACTIVE_REF: &str = "refs/heads/main";
const MANIFEST_MIGRATION: &str = "refs/situate/migrations/plugin-manifests/";

/// Name policy for the manifest codec. The target and its ancestry still need
/// validation against the contents of the pack.
pub fn allows_retained_ref(name: &[u8]) -> bool {
    retained_source(name).is_some()
}

pub(crate) fn retained_source(name: &[u8]) -> Option<Oid> {
    let hex = name.strip_prefix(MANIFEST_MIGRATION.as_bytes())?;
    if hex.len() != 40 || !hex.iter().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        return None;
    }
    Oid::from_str(std::str::from_utf8(hex).ok()?).ok()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitHistoryRoots {
    pub active: Oid,
    /// Direct refs, in bytewise name order, as used in the revision manifest.
    pub retained: Vec<(Vec<u8>, Oid)>,
}

impl GitHistoryRoots {
    pub(crate) fn commit_ids(&self) -> impl Iterator<Item = Oid> + '_ {
        std::iter::once(self.active).chain(self.retained.iter().map(|(_, oid)| *oid))
    }
}

#[derive(Debug)]
pub struct CapturedGitHistory {
    pub roots: GitHistoryRoots,
    pub pack: LocalPack,
}

/// Verifies a locally exported pack and installs its exact refs in a new private
/// bare repository. The staging parent must be stable, application-owned, and
/// outside every live workspace and repository. No working files, drafts,
/// configuration from the source, or workspace metadata are materialized.
pub fn stage_local_history(
    capture: CapturedGitHistory,
    private_staging: &Path,
    max_pack_bytes: u64,
) -> Result<StagedPack> {
    let parent = private_staging.canonicalize()?;
    for ancestor in parent.ancestors() {
        for name in [".situate", ".git", "HEAD"] {
            match ancestor.join(name).symlink_metadata() {
                Ok(_) => return Err(git_snapshot::invalid()),
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error.into()),
            }
        }
    }
    git_snapshot::validate_ref_names(&capture.roots)?;
    let staged = import_commits(
        capture.pack,
        &capture.roots.commit_ids().collect::<Vec<_>>(),
        &parent,
        max_pack_bytes,
    )?;
    git_snapshot::install_staged_refs(&staged, &capture.roots)?;
    Ok(staged)
}
