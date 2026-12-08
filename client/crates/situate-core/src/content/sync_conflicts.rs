use super::{
    FileContent, Result, classify_file,
    history_records::{Fact, Operation, invalid},
    lineage::{Continuity, HistoryCommit, trace_step, tree_image, validated_history_from},
};
use git2::{Blob, ObjectType, Oid, Repository};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

pub mod apply;
pub mod review;

const MAX_TRACE_STEPS: usize = 1_000_000;
const MAX_TEXT_BYTES: usize = 1024 * 1024;
const MAX_MERGE_INPUT_BYTES: usize = 16 * MAX_TEXT_BYTES;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ConflictRevisions {
    pub base: Oid,
    pub local: Oid,
    pub incoming: Oid,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EntryVersion {
    pub path: String,
    pub kind: EntryKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EntryKind {
    File { blob: Oid, mode: i32 },
    Directory,
}

/// State of this identity, not of its former pathname. An unrelated occupant
/// is represented in a separate comparison.
#[derive(Debug, PartialEq, Eq)]
pub enum ComparedEntry {
    Present(EntryVersion),
    Absent,
    Unproven,
}

impl ComparedEntry {
    fn version(&self) -> Option<&EntryVersion> {
        match self {
            Self::Present(version) => Some(version),
            _ => None,
        }
    }
}

/// `Reuse` may combine a destination path and mode with a blob from another
/// variant. Read those bytes by object ID from the retained input, not by opening
/// the proposed destination.
#[derive(Debug, PartialEq, Eq)]
pub enum Proposal {
    Remove,
    Reuse(EntryVersion),
    MergedText {
        path: String,
        mode: i32,
        bytes: Vec<u8>,
    },
    Review(ReviewReason),
}

#[derive(Debug, PartialEq, Eq)]
pub enum ReviewReason {
    Text,
    Binary,
    Structural,
    UnprovenIdentity,
    PathCollision,
    ContentLimit,
}

#[derive(Debug, PartialEq, Eq)]
pub struct EntryComparison {
    pub base: Option<EntryVersion>,
    pub local: ComparedEntry,
    pub incoming: ComparedEntry,
    pub proposal: Proposal,
}

#[derive(Debug, PartialEq, Eq)]
pub struct ConflictPlan {
    pub revisions: ConflictRevisions,
    pub entries: Vec<EntryComparison>,
}

impl ConflictPlan {
    /// A review entry blocks the whole proposal, including independently clean entries.
    pub fn requires_review(&self) -> bool {
        self.entries
            .iter()
            .any(|entry| matches!(entry.proposal, Proposal::Review(_)))
    }
}

/// Compares two independently validated active content histories in private bare repositories.
/// The tips are exact commit IDs, not ref names. Rejects unrelated or non-diverged
/// histories. This is a comparison, not a writable tree or an authorization: a
/// caller must retain the inputs for review and recheck the workspace, publication
/// scope and current revisions before using any reviewed result.
pub fn plan_conflicts(
    local: &Repository,
    local_tip: Oid,
    incoming: &Repository,
    incoming_tip: Oid,
) -> Result<ConflictPlan> {
    if !local.is_bare() || !incoming.is_bare() {
        return Err(invalid());
    }
    let mut budget = 100_000;
    let left_history = validated_history_from(local, local.find_commit(local_tip)?, &mut budget)?;
    let right_history =
        validated_history_from(incoming, incoming.find_commit(incoming_tip)?, &mut budget)?;
    let right_positions: HashMap<_, _> = right_history
        .iter()
        .enumerate()
        .map(|(i, item)| (item.commit.id(), i))
        .collect();
    let (left_base, right_base) = left_history
        .iter()
        .enumerate()
        .find_map(|(i, item)| right_positions.get(&item.commit.id()).map(|&j| (i, j)))
        .ok_or_else(invalid)?;
    if left_base == 0
        || right_base == 0
        || [
            &left_history[0],
            &right_history[0],
            &left_history[left_base],
        ]
        .iter()
        .any(|item| matches!(item.fact, Fact::Boundary { .. }))
    {
        return Err(invalid());
    }
    let base = &left_history[left_base].commit;
    let mut left = leaf_versions(local, left_history[0].commit.tree_id())?;
    let mut right = leaf_versions(incoming, right_history[0].commit.tree_id())?;
    let mut entries = Vec::new();
    let mut reservations = Vec::new();
    let mut trace_budget = MAX_TRACE_STEPS;
    let mut merge_budget = MAX_MERGE_INPUT_BYTES;
    for base_entry in leaf_versions(local, base.tree_id())?.into_values() {
        let local_entry = trace_side(
            &base_entry,
            &left_history[..left_base],
            &mut left,
            &mut trace_budget,
            &mut reservations,
            entries.len(),
        )?;
        let incoming_entry = trace_side(
            &base_entry,
            &right_history[..right_base],
            &mut right,
            &mut trace_budget,
            &mut reservations,
            entries.len(),
        )?;
        let proposal = compare(
            &base_entry,
            &local_entry,
            &incoming_entry,
            local,
            incoming,
            &mut merge_budget,
        )?;
        entries.push(EntryComparison {
            base: Some(base_entry),
            local: local_entry,
            incoming: incoming_entry,
            proposal,
        });
    }
    let left_displaced = displaced_roots(&left_history[..left_base]);
    let right_displaced = displaced_roots(&right_history[..right_base]);
    for path in left
        .keys()
        .chain(right.keys())
        .cloned()
        .collect::<BTreeSet<_>>()
    {
        let local = left.remove(&path);
        let incoming = right.remove(&path);
        let below_displaced = |roots: &HashSet<&str>| {
            path.match_indices('/')
                .any(|(i, _)| roots.contains(&path[..i]))
        };
        let proposal = match (&local, &incoming) {
            (Some(_), Some(_)) => Proposal::Review(ReviewReason::UnprovenIdentity),
            (Some(_), None) if below_displaced(&right_displaced) => {
                Proposal::Review(ReviewReason::Structural)
            }
            (None, Some(_)) if below_displaced(&left_displaced) => {
                Proposal::Review(ReviewReason::Structural)
            }
            (Some(entry), None) | (None, Some(entry)) => Proposal::Reuse(entry.clone()),
            (None, None) => return Err(invalid()),
        };
        entries.push(EntryComparison {
            base: None,
            local: local.map_or(ComparedEntry::Absent, ComparedEntry::Present),
            incoming: incoming.map_or(ComparedEntry::Absent, ComparedEntry::Present),
            proposal,
        });
    }
    flag_path_collisions(&mut entries, &reservations);
    entries.retain(|entry| {
        entry.base.as_ref() != entry.local.version()
            || entry.base.as_ref() != entry.incoming.version()
            || matches!(entry.proposal, Proposal::Review(_))
    });
    Ok(ConflictPlan {
        revisions: ConflictRevisions {
            base: base.id(),
            local: local_tip,
            incoming: incoming_tip,
        },
        entries,
    })
}

fn displaced_roots<'a>(history: &'a [HistoryCommit<'_>]) -> HashSet<&'a str> {
    history
        .iter()
        .filter_map(|item| match &item.operation {
            Some(Operation::Move { source, .. } | Operation::Delete { source }) => {
                Some(source.as_str())
            }
            _ => None,
        })
        .collect()
}

fn leaf_versions(repo: &Repository, tree: Oid) -> Result<BTreeMap<String, EntryVersion>> {
    let image = tree_image(repo, tree)?;
    Ok(image
        .iter()
        .filter_map(|(path, entry)| {
            let kind = if let Some((blob, mode)) = entry {
                EntryKind::File {
                    blob: *blob,
                    mode: *mode,
                }
            } else {
                let prefix = format!("{path}/");
                if image
                    .range(prefix.clone()..)
                    .next()
                    .is_some_and(|(next, _)| next.starts_with(&prefix))
                {
                    return None;
                }
                EntryKind::Directory
            };
            Some((
                path.clone(),
                EntryVersion {
                    path: path.clone(),
                    kind,
                },
            ))
        })
        .collect())
}

fn trace_side(
    base: &EntryVersion,
    history: &[HistoryCommit<'_>],
    tip: &mut BTreeMap<String, EntryVersion>,
    budget: &mut usize,
    reservations: &mut Vec<(String, usize)>,
    row: usize,
) -> Result<ComparedEntry> {
    let mut path = base.path.clone();
    for (index, item) in history.iter().enumerate().rev() {
        *budget = budget.checked_sub(1).ok_or_else(invalid)?;
        let next = index.checked_sub(1).map(|i| &history[i].fact);
        match trace_step(
            &mut path,
            base.kind == EntryKind::Directory,
            &item.commit,
            &item.fact,
            next,
            item.operation.as_ref(),
        )? {
            Continuity::Present => {}
            Continuity::Deleted => {
                reservations.push((path, row));
                return Ok(ComparedEntry::Absent);
            }
            Continuity::Missing | Continuity::Uncertain => {
                reservations.push((path, row));
                return Ok(ComparedEntry::Unproven);
            }
        }
    }
    Ok(match tip.remove(&path) {
        Some(entry) => ComparedEntry::Present(entry),
        // A formerly empty directory may now be represented by its children.
        None if base.kind == EntryKind::Directory => ComparedEntry::Present(EntryVersion {
            path,
            kind: EntryKind::Directory,
        }),
        None => return Err(invalid()),
    })
}

fn compare(
    base: &EntryVersion,
    local: &ComparedEntry,
    incoming: &ComparedEntry,
    left_repo: &Repository,
    right_repo: &Repository,
    budget: &mut usize,
) -> Result<Proposal> {
    if matches!(local, ComparedEntry::Unproven) || matches!(incoming, ComparedEntry::Unproven) {
        return Ok(Proposal::Review(ReviewReason::UnprovenIdentity));
    }
    let left = local.version();
    let right = incoming.version();
    if let Some(version) = select(Some(base), left, right) {
        return Ok(version.cloned().map_or(Proposal::Remove, Proposal::Reuse));
    }
    let (Some(left), Some(right)) = (left, right) else {
        return Ok(Proposal::Review(ReviewReason::Structural));
    };
    let Some(path) = select(base.path.as_str(), left.path.as_str(), right.path.as_str()) else {
        return Ok(Proposal::Review(ReviewReason::Structural));
    };
    let [
        EntryKind::File {
            blob: ancestor,
            mode: old_mode,
        },
        EntryKind::File {
            blob: ours,
            mode: left_mode,
        },
        EntryKind::File {
            blob: theirs,
            mode: right_mode,
        },
    ] = [base.kind, left.kind, right.kind]
    else {
        return Ok(Proposal::Review(ReviewReason::Structural));
    };
    let Some(mode) = select(old_mode, left_mode, right_mode) else {
        return Ok(Proposal::Review(ReviewReason::Structural));
    };
    if let Some(blob) = select(ancestor, ours, theirs) {
        return Ok(Proposal::Reuse(EntryVersion {
            path: path.to_owned(),
            kind: EntryKind::File { blob, mode },
        }));
    }
    let sources = [
        (left_repo, ancestor),
        (left_repo, ours),
        (right_repo, theirs),
    ];
    let mut total = 0;
    for (repo, id) in sources {
        let (size, _) = repo.odb()?.read_header(id)?;
        if size > MAX_TEXT_BYTES {
            return Ok(Proposal::Review(ReviewReason::ContentLimit));
        }
        total += size;
    }
    let Some(remaining) = budget.checked_sub(total) else {
        return Ok(Proposal::Review(ReviewReason::ContentLimit));
    };
    *budget = remaining;
    let ancestor = verified_blob(left_repo, ancestor)?;
    let ours = verified_blob(left_repo, ours)?;
    let theirs = verified_blob(right_repo, theirs)?;
    let [base, left, right] = [ancestor.content(), ours.content(), theirs.content()];
    if [base, left, right]
        .into_iter()
        .any(|bytes| !matches!(classify_file(bytes), Ok(FileContent::Text(_))))
    {
        return Ok(Proposal::Review(ReviewReason::Binary));
    }
    let mut ancestor = git2::MergeFileInput::new();
    let mut ours = git2::MergeFileInput::new();
    let mut theirs = git2::MergeFileInput::new();
    let result = git2::merge_file(
        ancestor.content(base),
        ours.content(left),
        theirs.content(right),
        None,
    )?;
    Ok(if result.is_automergeable() {
        Proposal::MergedText {
            path: path.to_owned(),
            mode,
            bytes: result.content().to_vec(),
        }
    } else {
        Proposal::Review(ReviewReason::Text)
    })
}

fn verified_blob(repo: &Repository, id: Oid) -> Result<Blob<'_>> {
    let blob = repo.find_blob(id)?;
    if Oid::hash_object(ObjectType::Blob, blob.content())? != id {
        return Err(invalid());
    }
    Ok(blob)
}

fn select<T: Eq>(base: T, local: T, incoming: T) -> Option<T> {
    if local == incoming || incoming == base {
        Some(local)
    } else if local == base {
        Some(incoming)
    } else {
        None
    }
}

#[derive(Default)]
struct PathClaims<'a> {
    spellings: BTreeSet<&'a str>,
    leaves: BTreeSet<usize>,
    branches: BTreeSet<usize>,
}

fn colliding_rows<'a>(
    entries: &'a [EntryComparison],
    reservations: &'a [(String, usize)],
) -> BTreeSet<usize> {
    let mut slots = HashMap::new();
    let mut claims = Vec::<PathClaims<'_>>::new();
    let mut claim = |path: &'a str, directory, row| {
        let mut parent = None;
        let mut components = path.split('/').peekable();
        while let Some(component) = components.next() {
            let id = *slots
                .entry((parent, super::sync_name_key(component)))
                .or_insert_with(|| {
                    claims.push(PathClaims::default());
                    claims.len() - 1
                });
            let node = &mut claims[id];
            node.spellings.insert(component);
            if directory || components.peek().is_some() {
                node.branches.insert(row);
            } else {
                node.leaves.insert(row);
            }
            parent = Some(id);
        }
    };
    for (row, entry) in entries.iter().enumerate() {
        match &entry.proposal {
            Proposal::Remove => {}
            Proposal::Reuse(entry) => claim(&entry.path, entry.kind == EntryKind::Directory, row),
            Proposal::MergedText { path, .. } => claim(path, false, row),
            Proposal::Review(_) => {
                for variant in [entry.local.version(), entry.incoming.version()]
                    .into_iter()
                    .flatten()
                {
                    claim(&variant.path, variant.kind == EntryKind::Directory, row);
                }
            }
        }
    }
    // A replacement may occupy the last path without inheriting the lost identity.
    for (path, row) in reservations {
        claim(path, false, *row);
    }
    claims
        .into_iter()
        .filter(|node| {
            node.leaves.len() > 1
                || ((!node.leaves.is_empty() || node.spellings.len() > 1)
                    && node.leaves.union(&node.branches).nth(1).is_some())
        })
        .flat_map(|node| node.leaves.into_iter().chain(node.branches))
        .collect()
}

fn flag_path_collisions(entries: &mut [EntryComparison], reservations: &[(String, usize)]) {
    for row in colliding_rows(entries, reservations) {
        if !matches!(entries[row].proposal, Proposal::Review(_)) {
            entries[row].proposal = Proposal::Review(ReviewReason::PathCollision);
        }
    }
}

#[cfg(test)]
mod tests;
