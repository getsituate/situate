use super::*;
use crate::{
    content::{GitHistorySelection, portable_drafts},
    sync_pack::export_workspace_ranges,
    sync_portable_conversations as chats, sync_portable_inventory as settings,
    sync_portable_plugins as plugins,
};
use git2::{RepositoryInitOptions, Signature, Tree};
use std::io::{Read, Write};

mod ancestry;

use crate::conversation_history::portable::stream::{
    Projection,
    git_tree::{VerifiedChats, check_tree, read_tree},
};

const DIR: i32 = 0o040000;
const MARKER: &str = ".situate";
const METHOD: &str = "working-method.md";

pub struct Records<'a, R> {
    pub settings: &'a [u8],
    pub conversations: R,
    pub conversation_limit: u64,
    pub plugins: &'a [u8],
    pub drafts: &'a [u8],
}

pub struct RestoredRecords {
    pub settings: Vec<u8>,
    pub plugins: Vec<u8>,
    pub drafts: Vec<u8>,
}

pub struct WorkspaceHistory {
    files: ValidatedGitHistory,
    target: Oid,
    #[cfg(target_os = "macos")]
    publications: usize,
    #[cfg(target_os = "macos")]
    pub(crate) projection: git_snapshot::WorkspaceProjection,
    owners: Owners,
    verified_chats: VerifiedChats,
}

struct Owners {
    trees: [Oid; 4],
    sources: Vec<Oid>,
}

impl WorkspaceHistory {
    #[cfg(target_os = "macos")]
    pub(crate) fn chat_tree(&self) -> (Oid, &VerifiedChats) {
        (self.owners.trees[0], &self.verified_chats)
    }

    pub fn owner_trees(&self) -> [Oid; 4] {
        self.owners.trees
    }

    pub fn target(&self) -> Oid {
        self.target
    }

    pub fn files(&self) -> &ValidatedGitHistory {
        &self.files
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn file_suffix(&self, local: &GitHistoryRoots) -> Result<Option<&[Oid]>> {
        if self.files.roots.retained != local.retained {
            return Ok(None);
        }
        let Some(objects) = self.projection.suffix(local.active) else {
            return Ok(None);
        };
        let HistoryStage::Authenticated(stage) = &self.files.stage else {
            return Err(git_snapshot::invalid());
        };
        stage.check_workspace()?;
        Ok(Some(objects))
    }

    /// Reopen a cached staging area only for the same authenticated inventory.
    /// The caller checks the pin, publication and ordered pack descriptors.
    #[cfg(target_os = "macos")]
    pub fn recheck(&self, roots: &GitHistoryRoots, targets: &[[u8; 20]]) -> Result<()> {
        if roots.active != self.target
            || self.publications != targets.len()
            || targets.last().map(|id| id.as_slice()) != Some(self.target.as_bytes())
        {
            return Err(git_snapshot::invalid());
        }
        let HistoryStage::Authenticated(stage) = &self.files.stage else {
            return Err(git_snapshot::invalid());
        };
        stage.check_workspace()?;
        let repo = Repository::open_bare(stage.path())?;
        let dir = cap_std::fs::Dir::open_ambient_dir(stage.path(), cap_std::ambient_authority())?;
        if crate::workspace_history::local_tip(&repo)? != Some(self.target)
            || git_snapshot::read_roots(&repo, &dir)? != self.files.roots
            || roots.retained != self.files.roots.retained
        {
            return Err(git_snapshot::invalid());
        }
        Ok(())
    }

    pub fn into_files(self) -> ValidatedGitHistory {
        self.files
    }

    pub fn chat_fingerprint(&self, limit: u64) -> Result<[u8; 32]> {
        Ok(self
            .verified_chats
            .fingerprint(self.owners.trees[0], limit)?
            .1)
    }

    pub fn read_records(
        &self,
        out: impl Write,
        conversation_limit: u64,
    ) -> Result<RestoredRecords> {
        let repo = Repository::open_bare(self.files.path())?;
        let history = self.owners.trees[0];
        read_tree(
            &repo,
            history,
            out,
            conversation_limit,
            Projection::VerifyPortable,
            &mut self.verified_chats.clone(),
        )?;
        self.read_other_records()
    }

    pub fn read_other_records(&self) -> Result<RestoredRecords> {
        let repo = Repository::open_bare(self.files.path())?;
        let [_, drafts, packages, header] = self.owners.trees;
        Ok(RestoredRecords {
            settings: settings::read_git_tree(&repo, header)?,
            plugins: plugins::read_workspace_tree(&repo, packages, &self.owners.sources)?,
            drafts: portable_drafts::read_git_tree(&repo, drafts)?,
        })
    }
}

pub struct WorkspaceCapture {
    pub roots: GitHistoryRoots,
    pub packs: Vec<LocalPack>,
}

/// The base is the authenticated predecessor, including when repacking all objects.
/// A range pack requires the predecessor's packs in their original order.
pub fn capture(
    files: &GitHistorySelection,
    records: Records<'_, impl Read>,
    base: Option<&WorkspaceHistory>,
    repack: bool,
    limit: u64,
) -> Result<WorkspaceCapture> {
    capture_records(files, records, base, repack, limit, |repo, input, limit| {
        Ok(chats::write_git_tree(repo, input, limit)?)
    })
}

#[cfg(target_os = "macos")]
pub fn capture_chats(
    files: &GitHistorySelection,
    records: Records<'_, &chats::ChatSnapshot>,
    base: Option<&WorkspaceHistory>,
    repack: bool,
    limit: u64,
) -> Result<WorkspaceCapture> {
    capture_records(
        files,
        records,
        base,
        repack,
        limit,
        |repo, snapshot, limit| {
            if snapshot.length > limit {
                return Err(std::io::Error::from(std::io::ErrorKind::FileTooLarge).into());
            }
            let authenticated = base
                .map(|b| Repository::open_bare(b.files.path()))
                .transpose()?;
            let prior = authenticated.as_ref().map(Repository::odb).transpose()?;
            snapshot.install_after(repo, prior.as_ref())
        },
    )
}

fn capture_records<R>(
    files: &GitHistorySelection,
    records: Records<'_, R>,
    base: Option<&WorkspaceHistory>,
    repack: bool,
    limit: u64,
    write: impl FnOnce(&Repository, R, u64) -> Result<Oid>,
) -> Result<WorkspaceCapture> {
    build(files, base, repack, limit, |repo| {
        let (packages, sources) = plugins::write_workspace_tree(repo, records.plugins)?;
        Ok(Owners {
            trees: [
                write(repo, records.conversations, records.conversation_limit)?,
                portable_drafts::write_git_tree(repo, records.drafts)?,
                packages,
                settings::write_git_tree(repo, records.settings)?,
            ],
            sources,
        })
    })
}

/// Publish a file change over a verified predecessor. The caller must compare
/// every portable owner digest with the predecessor's decoded records first.
#[cfg(target_os = "macos")]
pub fn capture_files(
    files: &GitHistorySelection,
    base: &WorkspaceHistory,
    repack: bool,
    limit: u64,
) -> Result<WorkspaceCapture> {
    build(files, Some(base), repack, limit, |_| {
        Ok(Owners {
            trees: base.owners.trees,
            sources: base.owners.sources.clone(),
        })
    })
}

fn build(
    files: &GitHistorySelection,
    base: Option<&WorkspaceHistory>,
    repack: bool,
    limit: u64,
    owners: impl FnOnce(&Repository) -> Result<Owners>,
) -> Result<WorkspaceCapture> {
    let private = tempfile::tempdir_in(files.staging())?;
    let mut options = RepositoryInitOptions::new();
    options.bare(true).external_template(false);
    let repo = Repository::init_opts(private.path(), &options)?;
    let prior = base
        .map(|b| Repository::open_bare(b.files.path()))
        .transpose()?;
    if let Some(prior) = &prior {
        // Never install an alternate in a workspace or in the on-disk staging configuration.
        let objects = prior.path().join("objects");
        repo.odb()?
            .add_disk_alternate(objects.to_str().ok_or_else(git_snapshot::invalid)?)?;
    }
    // Write owner records before attaching the file ODB. Otherwise an unrelated
    // loose object there could suppress an owner write without being selected.
    let Owners {
        trees: owners,
        sources,
    } = owners(&repo)?;
    let selected = files.stage_workspace_files(&repo, base.map(|b| b.files.roots()))?;
    let file_tip = repo.find_commit(files.roots().active)?;
    let root = repo.find_tree(crate::workspace_history::workspace_tree(
        &repo,
        &file_tip.tree()?,
        owners,
    )?)?;
    let metadata = root
        .get_name(MARKER)
        .ok_or_else(git_snapshot::invalid)?
        .id();
    let prior_odb = prior.as_ref().map(Repository::odb).transpose()?;
    let mut objects = selected.to_vec();
    let local_tip = ancestry::include_checkpoints(
        files,
        &repo,
        prior_odb.as_ref(),
        base.map(|history| &history.verified_chats),
        &mut objects,
    )?;
    let parent_ids = base
        .iter()
        .map(|b| b.target)
        .chain(local_tip)
        .chain(sources);
    let branches = parent_ids
        .map(|id| repo.find_commit(id))
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let mut parents: Vec<_> = branches.iter().collect();
    parents.push(&file_tip);
    let author = Signature::now("Situate", "workspace@situate.invalid")?;
    // A completed offline checkpoint is already a publication candidate if
    // it names this exact state and carries the required predecessor.
    let target = match local_tip.map(|id| repo.find_commit(id)).transpose()? {
        Some(local)
            if local.tree_id() == root.id()
                && local.parent_ids().eq(parents
                    .iter()
                    .filter(|p| p.id() != local.id())
                    .map(|p| p.id())) =>
        {
            local.id()
        }
        _ => {
            // git_commit_create freshens the tree even when it belongs to
            // an alternate. Never touch the selected or authenticated inputs.
            let bytes =
                repo.commit_create_buffer(&author, &author, WORKSPACE_MESSAGE, &root, &parents)?;
            crate::content::git_storage::write_object(&repo, git2::ObjectType::Commit, &bytes)?
        }
    };
    let roots = GitHistoryRoots {
        active: target,
        retained: files.roots().retained.clone(),
    };
    // Enumerate only the scratch repository. The file alternate may contain
    // unrelated history; include just the selection and the objects built over it.
    objects.extend([metadata, root.id(), target]);
    let local = Repository::open_bare(private.path())?;
    local.odb()?.foreach(|id| {
        objects.push(*id);
        true
    })?;
    if let Some(base) = base {
        for retained in &base.files.roots().retained {
            if files.roots().retained.binary_search(retained).is_err() {
                return Err(git_snapshot::invalid());
            }
        }
    }
    let prefix = if let Some(base) = base.filter(|_| !repack) {
        let HistoryStage::Authenticated(stage) = &base.files.stage else {
            return Err(git_snapshot::invalid());
        };
        if let Some(db) = &prior_odb {
            objects.retain(|id| !db.exists(*id));
        }
        Some(stage)
    } else {
        if let Some(db) = prior_odb {
            db.foreach(|id| {
                objects.push(*id);
                true
            })?;
        }
        None
    };
    objects.sort_unstable();
    objects.dedup();
    let packs = export_workspace_ranges(
        &repo,
        &objects,
        &root_ids(&roots),
        files.staging(),
        limit,
        prefix,
    )?;
    files.check_binding()?;
    Ok(WorkspaceCapture { roots, packs })
}

fn root_ids(roots: &GitHistoryRoots) -> Vec<[u8; 20]> {
    roots
        .commit_ids()
        .map(|id| id.as_bytes().try_into().expect("SHA-1"))
        .collect()
}

pub fn stage(
    packs: Vec<AuthenticatedPack>,
    roots: &GitHistoryRoots,
    targets: &[[u8; 20]],
    limits: PackPreflightLimits,
    private: &Path,
) -> Result<WorkspaceHistory> {
    stage_seeded(
        packs,
        roots,
        targets,
        limits,
        private,
        VerifiedChats::default(),
    )
}

#[cfg(target_os = "macos")]
pub fn stage_with_chats(
    packs: Vec<AuthenticatedPack>,
    roots: &GitHistoryRoots,
    targets: &[[u8; 20]],
    limits: PackPreflightLimits,
    private: &Path,
    local: Option<&chats::ChatSnapshot>,
) -> Result<WorkspaceHistory> {
    stage_seeded(
        packs,
        roots,
        targets,
        limits,
        private,
        local.map(|s| (*s.verified).clone()).unwrap_or_default(),
    )
}

fn stage_seeded(
    packs: Vec<AuthenticatedPack>,
    roots: &GitHistoryRoots,
    targets: &[[u8; 20]],
    limits: PackPreflightLimits,
    private: &Path,
    seed: VerifiedChats,
) -> Result<WorkspaceHistory> {
    let parent = staging_parent(private)?;
    git_snapshot::validate_ref_names(roots)?;
    #[cfg(target_os = "macos")]
    let pack_bytes = packs.iter().map(AuthenticatedPack::byte_length).sum();
    let staged = MaterializedPack::workspace_ranges(packs, &root_ids(roots), limits, &parent)?;
    let repo = Repository::open_bare(staged.path())?;
    let mut tips = Default::default();
    let (files, owners, verified_chats) = verify(&repo, roots, targets, None, &mut tips, seed)?;
    let mut projection = git_snapshot::WorkspaceProjection::default();
    let additions =
        git_snapshot::project_workspace_refs(&repo, None, &files, &tips, &mut projection)?;
    let directory = cap_std::fs::Dir::open_ambient_dir(repo.path(), cap_std::ambient_authority())?;
    crate::workspace_history::advance(&repo, &directory, files.active, None, roots.active)?;
    Ok(WorkspaceHistory {
        files: ValidatedGitHistory {
            stage: HistoryStage::Authenticated(staged),
            roots: files,
            additions,
            #[cfg(target_os = "macos")]
            pack_bytes,
        },
        owners,
        verified_chats,
        target: roots.active,
        #[cfg(target_os = "macos")]
        publications: targets.len(),
        #[cfg(target_os = "macos")]
        projection,
    })
}

#[cfg(target_os = "macos")]
pub fn extend(
    mut basis: WorkspaceHistory,
    packs: Vec<AuthenticatedPack>,
    roots: &GitHistoryRoots,
    targets: &[[u8; 20]],
    limits: PackPreflightLimits,
) -> Result<WorkspaceHistory> {
    git_snapshot::validate_ref_names(roots)?;
    let HistoryStage::Authenticated(stage) = &mut basis.files.stage else {
        return Err(git_snapshot::invalid());
    };
    let bytes: u64 = packs.iter().map(AuthenticatedPack::byte_length).sum();
    stage.extend_ranges(packs, &root_ids(roots), limits)?;
    let repo = Repository::open_bare(stage.path())?;
    let mut tips = std::collections::HashSet::from([basis.files.roots.active]);
    let (files, owners, verified_chats) = verify(
        &repo,
        roots,
        targets,
        Some((basis.publications, basis.target, &basis.owners)),
        &mut tips,
        basis.verified_chats,
    )?;
    basis.files.additions = git_snapshot::project_workspace_refs(
        &repo,
        Some((&basis.files.roots, &basis.files.additions)),
        &files,
        &tips,
        &mut basis.projection,
    )?;
    repo.reference_matching(
        ACTIVE_REF,
        roots.active,
        true,
        basis.target,
        WORKSPACE_MESSAGE,
    )?;
    basis.files.roots = files;
    basis.files.pack_bytes += bytes;
    basis.owners = owners;
    basis.verified_chats = verified_chats;
    basis.target = roots.active;
    basis.publications = targets.len();
    Ok(basis)
}

fn verify(
    repo: &Repository,
    roots: &GitHistoryRoots,
    targets: &[[u8; 20]],
    base: Option<(usize, Oid, &Owners)>,
    tips: &mut std::collections::HashSet<Oid>,
    seed: VerifiedChats,
) -> Result<(GitHistoryRoots, Owners, VerifiedChats)> {
    if targets.last().map(|id| id.as_slice()) != Some(roots.active.as_bytes()) {
        return Err(git_snapshot::invalid());
    }
    let start = if let Some((count, id, _)) = base {
        if count == 0 || count >= targets.len() || targets[count - 1] != id.as_bytes() {
            return Err(git_snapshot::invalid());
        }
        count
    } else {
        0
    };
    let mut latest = None;
    let mut verified = std::collections::HashSet::new();
    let mut checked = ancestry::CheckedTrees::default();
    checked.published = seed;
    if let Some((_, id, owners)) = base {
        verified.insert(id);
        checked.include_verified(owners);
    }
    for i in start..targets.len() {
        let id = Oid::from_bytes(&targets[i])?;
        let previous = i
            .checked_sub(1)
            .map(|p| Oid::from_bytes(&targets[p]))
            .transpose()?;
        let node = ancestry::read(repo, id, &mut checked, ancestry::Role::Publication)?;
        tips.insert(node.files);
        if previous.is_some() && node.branches.first().copied() != previous {
            return Err(git_snapshot::invalid());
        }
        let private = &node.branches[usize::from(previous.is_some())..];
        if private.len() > 1 {
            return Err(git_snapshot::invalid());
        }
        if !private.is_empty() {
            checked.seed_ancestors_from_publication();
        }
        let mut pending = private.to_vec();
        while let Some(parent) = pending.pop() {
            if verified.insert(parent) {
                let checkpoint =
                    ancestry::read(repo, parent, &mut checked, ancestry::Role::Ancestor)?;
                tips.insert(checkpoint.files);
                pending.extend(checkpoint.branches);
            }
        }
        if !verified.insert(id) {
            return Err(git_snapshot::invalid());
        }
        latest = Some((node.files, node.owners));
    }
    let (active, owners) = latest.ok_or_else(git_snapshot::invalid)?;
    Ok((
        GitHistoryRoots {
            active,
            retained: roots.retained.clone(),
        },
        owners,
        checked.published,
    ))
}

fn verify_tree(repo: &Repository, root: &Tree<'_>, files: &Tree<'_>) -> Result<[Oid; 4]> {
    let marker = |tree: &Tree<'_>| {
        tree.get_name(MARKER)
            .map(|e| repo.find_tree(e.id()))
            .transpose()
    };
    let metadata = marker(root)?.ok_or_else(git_snapshot::invalid)?;
    let original = marker(files)?;
    if root.len() != files.len() + usize::from(original.is_none())
        || metadata.len() != WORKSPACE_DIRS.len() + original.as_ref().map_or(0, Tree::len)
    {
        return Err(git_snapshot::invalid());
    }
    for entry in files {
        if entry.name_bytes() != MARKER.as_bytes() {
            let other = root
                .get_name_bytes(entry.name_bytes())
                .ok_or_else(git_snapshot::invalid)?;
            if other.id() != entry.id() || other.filemode_raw() != entry.filemode_raw() {
                return Err(git_snapshot::invalid());
            }
        }
    }
    let method = |tree: &Tree<'_>| tree.get_name(METHOD).map(|e| (e.id(), e.filemode_raw()));
    if original.as_ref().and_then(method) != method(&metadata) {
        return Err(git_snapshot::invalid());
    }
    let mut owners = [Oid::ZERO_SHA1; 4];
    for (name, id) in WORKSPACE_DIRS.into_iter().zip(&mut owners) {
        *id = metadata
            .get_name(name)
            .filter(|e| e.filemode_raw() == DIR)
            .ok_or_else(git_snapshot::invalid)?
            .id();
    }
    Ok(owners)
}
