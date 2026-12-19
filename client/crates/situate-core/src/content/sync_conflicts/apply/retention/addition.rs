use super::super::{
    BlobSource, Choice, Resolution,
    automatic::{automatic_choices, project_copy, proven_writes},
    named_copy, reviewed_layout, verified_blob,
};
use crate::{
    content::{
        Result,
        git_snapshot::{invalid, portable_name},
        history_records::{Envelope, Fact, Operation},
        lineage::tree_image,
        paths,
        sync_conflicts::{ConflictPlan, Proposal},
    },
    sync_git_snapshot::{ResolvedAddition, ResolvedCopy},
};
use git2::{Commit, ObjectType, Oid, Repository};
use std::{collections::HashMap, path::Path};

const MAX_COPIES: usize = 256;

pub(in crate::content) fn commit_body(
    record: &Envelope,
    local: Oid,
    incoming: Oid,
) -> Result<String> {
    let identity = "Situate <content@situate.invalid> 0 +0000";
    let tree = &record.result_tree;
    let message = record.message("native.history.externalChanges")?;
    Ok(format!(
        "tree {tree}\nparent {local}\nparent {incoming}\nauthor {identity}\ncommitter {identity}\n\n{message}"
    ))
}

// Both parent closures must have been validated before replay. Do not
// recursively verify older merges while tracing a divergent suffix.
pub(in crate::content) fn verify(
    repo: &Repository,
    commit: &Commit<'_>,
) -> Result<ResolvedAddition> {
    let record = Envelope::read(commit)?;
    let Fact::Merge { label, operations } = &record.fact else {
        return Err(invalid());
    };
    let local = commit.parent_id(0)?;
    let incoming = commit.parent_id(1)?;
    let tree = commit.tree_id();
    let expected = commit_body(&record, local, incoming)?;
    if Oid::hash_object(ObjectType::Commit, expected.as_bytes())? != commit.id()
        || repo.odb()?.read(commit.id())?.data() != expected.as_bytes()
    {
        return Err(invalid());
    }
    let plan = super::transitions::plan(repo, local, incoming)?;
    if repo.merge_base(local, incoming)? != plan.revisions.base {
        return Err(invalid());
    }
    let (copies, writes) = replay(repo, &plan, tree, label, operations)?;
    Ok(ResolvedAddition {
        projection: commit.id(),
        local_predecessor: local,
        incoming_source: incoming,
        copies,
        writes,
    })
}

// Resolve against the exact two parents. Copy names, rewritten task IDs and
// proven writes are derived, never trusted as claims from the sender.
pub(in crate::content) fn replay(
    repo: &Repository,
    plan: &ConflictPlan,
    tree: Oid,
    label: &str,
    operations: &[Operation],
) -> Result<(Vec<ResolvedCopy>, Vec<String>)> {
    portable_name(label)?;
    if paths::validate_portable_path(label)?.len() != 1
        || super::transitions::structural(plan)? != operations
    {
        return Err(invalid());
    }
    let choices = automatic_choices(repo, repo, plan, label).map_err(|_| invalid())?;
    let mut writes = proven_writes(repo, repo, plan)?;
    super::transitions::moved_writes(plan, &mut writes)?;
    let layout = reviewed_layout(repo, repo, plan, &choices, true).map_err(|_| invalid())?;
    let after = tree_image(repo, tree)?;
    if after != layout.image {
        return Err(invalid());
    }
    let mut before = tree_image(repo, repo.find_commit(plan.revisions.local)?.tree_id())?;
    // Plans name leaves only. Apply their moves and deletions before
    // checking writes; additions may reuse a vacated name.
    for operation in operations {
        match operation {
            Operation::Delete { source } => {
                before.remove(source).ok_or_else(invalid)?;
            }
            Operation::Move {
                source,
                destination,
            } => {
                let entry = before.remove(source).ok_or_else(invalid)?;
                if before.insert(destination.clone(), entry).is_some() {
                    return Err(invalid());
                }
            }
            _ => return Err(invalid()),
        }
    }
    for (path, entry) in before {
        if after.get(&path) != Some(&entry)
            && !(writes.contains(&path)
                && matches!(
                    (entry, after.get(&path)),
                    (Some((_, 0o100644)), Some(Some((_, 0o100644))))
                ))
        {
            return Err(invalid());
        }
    }
    for (blob, source) in layout.blobs {
        if let BlobSource::Generated(bytes) = source
            && verified_blob(repo, blob)?.content() != bytes.as_ref()
        {
            return Err(invalid());
        }
    }
    Ok((
        resolved_copies(plan, choices)?,
        writes.into_iter().collect(),
    ))
}

pub(super) fn resolved_copies(
    plan: &ConflictPlan,
    choices: Vec<Resolution>,
) -> Result<Vec<ResolvedCopy>> {
    let mut copies = Vec::new();
    for resolution in choices {
        let Choice::KeepBoth { incoming_name } = resolution.choice else {
            continue;
        };
        let row = &plan.entries[resolution.entry];
        let Proposal::Review(reason) = &row.proposal else {
            return Err(invalid());
        };
        let (primary, copy) =
            named_copy(resolution.entry, row, reason, &incoming_name).map_err(|_| invalid())?;
        let source = row.incoming.version().ok_or_else(invalid)?;
        if copies.len() == MAX_COPIES {
            return Err(invalid());
        }
        copies.push(ResolvedCopy {
            incoming_source_path: source.path.clone(),
            primary_path: primary.path.clone(),
            copy_path: copy.path,
        });
    }
    copies.sort_unstable_by(|a, b| a.incoming_source_path.cmp(&b.incoming_source_path));
    if copies
        .windows(2)
        .any(|pair| pair[0].incoming_source_path == pair[1].incoming_source_path)
    {
        return Err(invalid());
    }
    Ok(copies)
}

#[derive(Debug)]
pub struct ResolvedCopyBlobs {
    pub source_blob: Oid,
    pub copy_blob: Oid,
    pub identities: HashMap<String, String>,
}

impl ResolvedAddition {
    /// Reads the retained source and the exact projected sibling. Equality does
    /// not authorize live installation or replacement of either file.
    pub fn copy_blobs(&self, repo: &Repository, copy: &ResolvedCopy) -> Result<ResolvedCopyBlobs> {
        if !self.copies.contains(copy) {
            return Err(invalid());
        }
        let source = repo
            .find_commit(self.incoming_source)?
            .tree()?
            .get_path(Path::new(&copy.incoming_source_path))?;
        let projected = repo
            .find_commit(self.projection)?
            .tree()?
            .get_path(Path::new(&copy.copy_path))?;
        if !matches!(source.filemode_raw(), 0o100644 | 0o100755)
            || source.filemode_raw() != projected.filemode_raw()
        {
            return Err(invalid());
        }
        let source_blob = source.id();
        let copy_blob = projected.id();
        let identities = if source_blob == copy_blob {
            HashMap::new()
        } else {
            let input = verified_blob(repo, source_blob)?;
            let replay = project_copy(
                self.local_predecessor,
                self.incoming_source,
                &copy.incoming_source_path,
                &copy.copy_path,
                input.content(),
            )
            .map_err(|_| invalid())?
            .ok_or_else(invalid)?;
            if replay.source.as_bytes() != verified_blob(repo, copy_blob)?.content() {
                return Err(invalid());
            }
            replay.identities.into_iter().collect()
        };
        Ok(ResolvedCopyBlobs {
            source_blob,
            copy_blob,
            identities,
        })
    }
}
