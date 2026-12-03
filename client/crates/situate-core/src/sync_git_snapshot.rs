use crate::{
    content::{Result, git_snapshot},
    sync_pack::{
        LocalPack, MaterializedPack, PackPreflightLimits, StagedPack, decode_authenticated_pack,
        import_commits, materialize_decoded_pack,
    },
};
use git2::{Oid, Repository};
use situate_sync_protocol::AuthenticatedPack;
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
    /// Interprets authenticated manifest roots using the content writer's ref names.
    pub fn from_manifest(
        active: [u8; 20],
        retained: impl IntoIterator<Item = (Vec<u8>, [u8; 20])>,
    ) -> Result<Self> {
        let retained = retained
            .into_iter()
            .map(|(name, id)| Ok((name, Oid::from_bytes(&id)?)))
            .collect::<Result<Vec<_>>>()?;
        let roots = Self {
            active: Oid::from_bytes(&active)?,
            retained,
        };
        git_snapshot::validate_ref_names(&roots)?;
        Ok(roots)
    }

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
    let parent = staging_parent(private_staging)?;
    git_snapshot::validate_ref_names(&capture.roots)?;
    let staged = import_commits(
        capture.pack,
        &capture.roots.commit_ids().collect::<Vec<_>>(),
        &parent,
        max_pack_bytes,
    )?;
    git_snapshot::install_staged_refs(staged.repository(), &capture.roots)?;
    Ok(staged)
}

/// Private bare history verified by both the bounded Git reader and the content writer.
pub struct ValidatedGitHistory {
    pack: MaterializedPack,
    #[cfg(target_os = "macos")]
    roots: GitHistoryRoots,
}

impl ValidatedGitHistory {
    pub fn path(&self) -> &Path {
        self.pack.path()
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn roots(&self) -> &GitHistoryRoots {
        &self.roots
    }
}

/// Accepts one authenticated ordinary pack. Startup recovery and workspace activation
/// are separate: only a private bare history with its exact verified refs is returned.
pub fn stage_authenticated_history(
    pack: AuthenticatedPack,
    roots: &GitHistoryRoots,
    limits: PackPreflightLimits,
    private_staging: &Path,
) -> Result<ValidatedGitHistory> {
    let parent = staging_parent(private_staging)?;
    git_snapshot::validate_ref_names(roots)?;
    let ids = roots
        .commit_ids()
        .map(|id| id.as_bytes().try_into().expect("Git SHA-1 object ID"))
        .collect::<Vec<_>>();
    let decoded = decode_authenticated_pack(pack, limits, &parent)?;
    let staged = materialize_decoded_pack(decoded, &ids, &parent)?;
    let repo = Repository::open_bare(staged.path())?;
    git_snapshot::install_staged_refs(&repo, roots)?;
    Ok(ValidatedGitHistory {
        pack: staged,
        #[cfg(target_os = "macos")]
        roots: roots.clone(),
    })
}

pub(crate) fn staging_parent(private_staging: &Path) -> Result<std::path::PathBuf> {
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
    Ok(parent)
}
