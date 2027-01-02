use super::*;
use crate::{
    content::{GitHistorySelection, portable_drafts},
    sync_pack::export_workspace_ranges,
    sync_portable_conversations as chats, sync_portable_inventory as settings,
    sync_portable_plugins as plugins,
};
use git2::RepositoryInitOptions;
use std::collections::HashMap;
use std::io::{Read, Write};

mod ancestry;

use crate::conversation_history::portable::stream::{
    Projection,
    git_tree::{VerifiedChats, check_tree, read_tree},
};

const MARKER: &str = ".situate";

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
    publications: HashMap<Oid, Publication>,
    #[cfg(any(target_vendor = "apple", windows))]
    pub(crate) projection: git_snapshot::WorkspaceProjection,
    owners: Owners,
    verified_chats: VerifiedChats,
}

// Only signed checkpoints can supply a cursor's comparison tree. Keep the
// digest computed during validation, not another copy of each inventory.
#[derive(Clone, Copy)]
struct Publication {
    #[cfg(any(target_vendor = "apple", windows))]
    chats: Oid,
    plugins: Oid,
    plugin_digest: [u8; 32],
}

fn plugin_digest(bytes: &[u8]) -> [u8; 32] {
    use ring::digest::{SHA256, digest};
    digest(&SHA256, bytes).as_ref().try_into().expect("SHA-256")
}

struct Owners {
    trees: [Oid; 4],
    sources: Vec<Oid>,
}

impl WorkspaceHistory {
    #[cfg(any(target_vendor = "apple", windows))]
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

    #[cfg(any(target_vendor = "apple", windows))]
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
    #[cfg(any(target_vendor = "apple", windows))]
    pub fn recheck(&self, roots: &GitHistoryRoots, targets: &[[u8; 20]]) -> Result<()> {
        if roots.active != self.target
            || self.publications.len() != targets.len()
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

    pub fn write_chats(&self, out: impl Write, conversation_limit: u64) -> Result<()> {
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
        Ok(())
    }

    fn published(&self, id: [u8; 20]) -> Option<&Publication> {
        self.publications.get(&Oid::from_bytes(&id).ok()?)
    }

    #[cfg(any(target_vendor = "apple", windows))]
    pub(crate) fn published_chat_trees<'a>(
        &'a self,
        targets: &'a [[u8; 20]],
        through: Option<[u8; 20]>,
    ) -> impl Iterator<Item = ([u8; 20], Oid)> + Clone + 'a {
        targets
            .iter()
            .rev()
            .skip_while(move |id| through.is_some_and(|last| last != **id))
            .skip(1)
            .filter_map(|id| self.published(*id).map(|p| (*id, p.chats)))
    }

    #[cfg(any(target_vendor = "apple", windows))]
    pub(crate) fn previous_chats(
        &self,
        publications: impl Iterator<Item = [u8; 20]>,
        expected: [u8; 32],
        limit: u64,
    ) -> Result<Option<(Oid, VerifiedChats)>> {
        let mut verified = self.verified_chats.clone();
        let mut last = self.owners.trees[0];
        if verified.fingerprint(last, limit)?.1 == expected {
            return Ok(Some((last, verified)));
        }
        let repo = Repository::open_bare(self.files.path())?;
        for entry in publications.filter_map(|id| self.published(id)) {
            let tree = entry.chats;
            if tree == last {
                continue;
            }
            last = tree;
            check_tree(
                &repo,
                tree,
                limit,
                Projection::VerifyPortable,
                &mut verified,
            )?;
            if verified.fingerprint(tree, limit)?.1 == expected {
                return Ok(Some((tree, verified)));
            }
        }
        Ok(None)
    }

    pub fn plan_plugin_step<'a>(
        &self,
        root: &Path,
        original: &'a [u8],
        incoming: &[u8],
        mut publications: impl Iterator<Item = [u8; 20]>,
        expected: [u8; 32],
        staging: &'a Path,
    ) -> Result<Option<plugins::PluginStep<'a>>> {
        let target = self
            .publications
            .get(&self.target)
            .ok_or_else(git_snapshot::invalid)?;
        if plugin_digest(incoming) != target.plugin_digest {
            return Err(git_snapshot::invalid());
        }
        let base = if plugin_digest(original) == expected {
            None
        } else {
            let Some(tree) = publications.find_map(|id| {
                let proof = self.published(id)?;
                (proof.plugin_digest == expected).then_some(proof.plugins)
            }) else {
                return Ok(None);
            };
            Some(tree)
        };
        // Merges must not add objects to the verified publication.
        let odb = git2::Odb::new()?;
        odb.add_new_mempack_backend(1)?;
        let objects = self.files.path().join("objects");
        odb.add_disk_alternate(objects.to_str().ok_or_else(git_snapshot::invalid)?)?;
        let repo = Repository::from_odb(odb)?;
        Ok(plugins::plan_portable_step(
            root,
            original,
            &repo,
            base,
            target.plugins,
            incoming,
            staging,
        )?)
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

#[cfg(any(target_vendor = "apple", windows))]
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
#[cfg(any(target_vendor = "apple", windows))]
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
            let bytes = crate::workspace_history::checkpoint_bytes(&repo, &root, &parents)?;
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

#[cfg(any(target_vendor = "apple", windows))]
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
    let staged = MaterializedPack::workspace_ranges(packs, &root_ids(roots), limits, &parent)?;
    let repo = Repository::open_bare(staged.path())?;
    let mut tips = Default::default();
    let mut publications = HashMap::new();
    let (files, owners, verified_chats) = verify(
        &repo,
        roots,
        targets,
        None,
        &mut publications,
        &mut tips,
        seed,
    )?;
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
        },
        owners,
        verified_chats,
        target: roots.active,
        publications,
        #[cfg(any(target_vendor = "apple", windows))]
        projection,
    })
}

#[cfg(any(target_vendor = "apple", windows))]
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
    stage.extend_ranges(packs, &root_ids(roots), limits)?;
    let repo = Repository::open_bare(stage.path())?;
    let mut tips = std::collections::HashSet::from([basis.files.roots.active]);
    let (files, owners, verified_chats) = verify(
        &repo,
        roots,
        targets,
        Some((basis.target, &basis.owners)),
        &mut basis.publications,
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
    basis.owners = owners;
    basis.verified_chats = verified_chats;
    basis.target = roots.active;
    Ok(basis)
}

fn verify(
    repo: &Repository,
    roots: &GitHistoryRoots,
    targets: &[[u8; 20]],
    base: Option<(Oid, &Owners)>,
    publications: &mut HashMap<Oid, Publication>,
    tips: &mut std::collections::HashSet<Oid>,
    seed: VerifiedChats,
) -> Result<(GitHistoryRoots, Owners, VerifiedChats)> {
    if targets.last().map(|id| id.as_slice()) != Some(roots.active.as_bytes()) {
        return Err(git_snapshot::invalid());
    }
    let start = if let Some((id, _)) = base {
        let count = publications.len();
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
    if let Some((id, owners)) = base {
        verified.insert(id);
        checked.include_verified(
            owners,
            publications
                .get(&id)
                .ok_or_else(git_snapshot::invalid)?
                .plugin_digest,
        );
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
        if !verified.insert(id)
            || publications
                .insert(
                    id,
                    Publication {
                        #[cfg(any(target_vendor = "apple", windows))]
                        chats: node.owners.trees[0],
                        plugins: node.owners.trees[2],
                        plugin_digest: node.plugin_digest,
                    },
                )
                .is_some()
        {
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
