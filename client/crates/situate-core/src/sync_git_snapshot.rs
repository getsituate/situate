use crate::{
    content::{Result, git_snapshot},
    sync_pack::{LocalPack, MaterializedPack, PackPreflightLimits, StagedPack, import_commits},
};
use git2::{Oid, Repository};
use situate_sync_protocol::AuthenticatedPack;
use std::path::Path;

pub(crate) mod records;
pub mod workspace;

pub const ACTIVE_REF: &str = "refs/heads/main";
const MANIFEST_MIGRATION: &str = "refs/situate/migrations/plugin-manifests/";
pub(crate) const FILE_REF: &str = "refs/situate/files";
pub(crate) const WORKSPACE_MESSAGE: &str = "Situate workspace v1\n";
pub(crate) const WORKSPACE_DIRS: [&str; 4] = ["conversations", "drafts", "plugins", "settings"];

/// Name policy for the manifest codec. The target and its ancestry still need
/// validation against the contents of the pack.
pub fn allows_retained_ref(name: &[u8]) -> bool {
    retained_source(name).is_some()
}

pub(crate) fn retained_source(name: &[u8]) -> Option<Oid> {
    ref_oid(name.strip_prefix(MANIFEST_MIGRATION.as_bytes())?)
}

fn ref_oid(hex: &[u8]) -> Option<Oid> {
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
    Ok(stage_local(capture, private_staging, max_pack_bytes)?.0)
}

fn stage_local(
    capture: CapturedGitHistory,
    private_staging: &Path,
    max_pack_bytes: u64,
) -> Result<(StagedPack, git_snapshot::ResolvedAdditions)> {
    let parent = staging_parent(private_staging)?;
    git_snapshot::validate_ref_names(&capture.roots)?;
    let staged = import_commits(
        capture.pack,
        &capture.roots.commit_ids().collect::<Vec<_>>(),
        &parent,
        max_pack_bytes,
    )?;
    let additions = git_snapshot::install_staged_refs(staged.repository(), &capture.roots)?;
    Ok((staged, additions))
}

/// Private bare history verified by both the bounded Git reader and the content writer.
pub struct ValidatedGitHistory {
    stage: HistoryStage,
    roots: GitHistoryRoots,
    additions: std::collections::BTreeMap<Oid, ResolvedAddition>,
}

enum HistoryStage {
    Authenticated(MaterializedPack),
    Local(StagedPack),
}

/// Exact commits and copy paths for a retained resolution. A copy path is not a
/// translation of a live reference from the incoming history.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ResolvedAddition {
    pub projection: Oid,
    pub local_predecessor: Oid,
    pub incoming_source: Oid,
    pub copies: Vec<ResolvedCopy>,
    /// Sorted paths with the same proven file lineage on both inputs and an
    /// exact projection that differs from at least one of them.
    pub writes: Vec<String>,
}

#[derive(Clone, Debug, Eq, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct ResolvedCopy {
    pub incoming_source_path: String,
    pub primary_path: String,
    pub copy_path: String,
}

impl ValidatedGitHistory {
    pub fn path(&self) -> &Path {
        match &self.stage {
            HistoryStage::Authenticated(pack) => pack.path(),
            HistoryStage::Local(pack) => pack.repository().path(),
        }
    }

    #[cfg(any(target_vendor = "apple", windows))]
    pub(crate) fn checked_stage(&self) -> Result<bool> {
        let HistoryStage::Authenticated(stage) = &self.stage else {
            return Ok(false);
        };
        stage.check_workspace()?;
        Ok(true)
    }

    pub fn roots(&self) -> &GitHistoryRoots {
        &self.roots
    }

    pub fn validate_checkout_paths(&self) -> Result<()> {
        if cfg!(windows) {
            let repo = Repository::open_bare(self.path())?;
            let tree = repo.find_commit(self.roots.active)?.tree()?;
            git_snapshot::validate_checkout_paths(&repo, &tree)?;
        }
        Ok(())
    }

    pub fn resolved_addition(&self, projection: Oid) -> Option<&ResolvedAddition> {
        self.additions.get(&projection)
    }
}

pub(crate) fn stage_projected_repository(
    repo: &git2::Repository,
    roots: GitHistoryRoots,
    staging: &Path,
) -> Result<ValidatedGitHistory> {
    let staged = git_snapshot::stage_projection(repo, &roots, staging)?;
    let additions = git_snapshot::install_staged_refs(staged.repository(), &roots)?;
    Ok(ValidatedGitHistory {
        stage: HistoryStage::Local(staged),
        roots,
        additions,
    })
}

#[cfg(test)]
pub(crate) fn stage_projected_addition(
    capture: CapturedGitHistory,
    private_staging: &Path,
    max_pack_bytes: u64,
) -> Result<ValidatedGitHistory> {
    let roots = capture.roots.clone();
    let (staged, additions) = stage_local(capture, private_staging, max_pack_bytes)?;
    Ok(ValidatedGitHistory {
        stage: HistoryStage::Local(staged),
        roots,
        additions,
    })
}

#[cfg(all(test, any(target_os = "macos", windows)))]
pub(crate) fn stage_authenticated_history(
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
    let staged = MaterializedPack::workspace_ranges(vec![pack], &ids, limits, &parent)?;
    let repo = Repository::open_bare(staged.path())?;
    let additions = git_snapshot::install_staged_refs(&repo, roots)?;
    Ok(ValidatedGitHistory {
        stage: HistoryStage::Authenticated(staged),
        roots: roots.clone(),
        additions,
    })
}

pub(crate) fn staging_parent(private_staging: &Path) -> Result<std::path::PathBuf> {
    let parent = private_staging.canonicalize()?;
    if !crate::durable_storage::git_staging_is_independent(&parent)? {
        return Err(git_snapshot::invalid());
    }
    Ok(parent)
}
