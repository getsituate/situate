use super::history_records::{Envelope, Fact, Operation, below, invalid};
use super::*;
use std::collections::BTreeMap;

const MAX_ENTRIES: usize = 10_000;
const MAX_DEPTH: usize = 64;
const MAX_METADATA: usize = 16 * 1024 * 1024;
pub(super) type TreeImage = BTreeMap<String, Option<(Oid, i32)>>;

pub(super) struct HistoryCommit<'repo> {
    pub commit: git2::Commit<'repo>,
    pub fact: Fact,
    pub operation: Option<Operation>,
}

pub(super) fn tree_image(repo: &Repository, id: Oid) -> Result<TreeImage> {
    fn visit(
        repo: &Repository,
        id: Oid,
        prefix: &str,
        depth: usize,
        image: &mut TreeImage,
    ) -> Result<()> {
        if depth > MAX_DEPTH || repo.odb()?.read_header(id)?.0 > super::tree_facts::MAX_TREE_BYTES {
            return Err(invalid());
        }
        for entry in &repo.find_tree(id)? {
            if image.len() >= MAX_ENTRIES {
                return Err(invalid());
            }
            let name = entry.name()?;
            if prefix.len() + name.len() + 1 > 4096 {
                return Err(invalid());
            }
            let path = if prefix.is_empty() {
                name.to_owned()
            } else {
                format!("{prefix}/{name}")
            };
            if path.len() > 4096 {
                return Err(invalid());
            }
            paths::validate_tree_path(&path, entry.filemode() == 0o040000)?;
            match entry.filemode() {
                0o040000 => {
                    image.insert(path.clone(), None);
                    visit(repo, entry.id(), &path, depth + 1, image)?;
                }
                0o100644 | 0o100755 => {
                    image.insert(path, Some((entry.id(), entry.filemode())));
                }
                _ => return Err(invalid()),
            }
        }
        Ok(())
    }
    let mut image = TreeImage::new();
    visit(repo, id, "", 0, &mut image)?;
    Ok(image)
}

pub(super) fn write_image(repo: &Repository, image: &TreeImage) -> Result<Oid> {
    fn write(repo: &Repository, image: &TreeImage, prefix: &str, depth: usize) -> Result<Oid> {
        if depth > MAX_DEPTH {
            return Err(invalid());
        }
        let mut builder = repo.treebuilder(None)?;
        for (path, entry) in image {
            let Some(name) = path.strip_prefix(prefix) else {
                continue;
            };
            if name.contains('/') {
                continue;
            }
            if let Some((id, mode)) = entry {
                builder.insert(name, *id, *mode)?;
            } else {
                builder.insert(
                    name,
                    write(repo, image, &format!("{path}/"), depth + 1)?,
                    0o040000,
                )?;
            }
        }
        git_storage::write_tree(repo, &mut builder)
    }
    if image.len() > MAX_ENTRIES {
        return Err(invalid());
    }
    write(repo, image, "", 0)
}

pub(super) fn apply_operation(
    before: &TreeImage,
    result: &TreeImage,
    operation: &Operation,
    patches: &[String],
) -> Result<TreeImage> {
    let mut expected = before.clone();
    match operation {
        Operation::Write { .. } => return Err(invalid()),
        Operation::Move {
            source,
            destination,
        } => {
            if !before.contains_key(source) || before.contains_key(destination) {
                return Err(invalid());
            }
            for (path, entry) in before.iter().filter(|(path, _)| below(path, source)) {
                expected.remove(path);
                expected.insert(format!("{destination}{}", &path[source.len()..]), *entry);
            }
        }
        Operation::Delete { source } => {
            if !before.contains_key(source) {
                return Err(invalid());
            }
            expected.retain(|path, _| !below(path, source));
        }
        Operation::CreateBatch { destinations } => {
            for destination in destinations {
                if before.contains_key(destination) {
                    return Err(invalid());
                }
                let Some(Some(created)) = result.get(destination) else {
                    return Err(invalid());
                };
                expected.insert(destination.clone(), Some(*created));
            }
        }
        Operation::Create { destination } => {
            if before.contains_key(destination) || !result.contains_key(destination) {
                return Err(invalid());
            }
            for (path, entry) in result.iter().filter(|(path, _)| below(path, destination)) {
                expected.insert(path.clone(), *entry);
            }
        }
    }
    for path in patches {
        if !matches!(operation, Operation::Move { .. }) || !is_markdown(path) {
            return Err(invalid());
        }
        let Some(Some((_, old_mode))) = expected.get(path) else {
            return Err(invalid());
        };
        let Some(Some((id, mode))) = result.get(path) else {
            return Err(invalid());
        };
        if mode != old_mode {
            return Err(invalid());
        }
        expected.insert(path.clone(), Some((*id, *mode)));
    }
    Ok(expected)
}

pub(super) fn completed_operation(
    repo: &Repository,
    commit: &git2::Commit<'_>,
) -> Result<Option<Operation>> {
    completed_with_budget(repo, commit, &mut 100_000)
}

pub(super) fn completed_with_budget(
    repo: &Repository,
    commit: &git2::Commit<'_>,
    remaining: &mut usize,
) -> Result<Option<Operation>> {
    let record = Envelope::read(commit)?;
    validate_completion(repo, commit, &record.fact, remaining)
}

impl<'repo> HistoryCommit<'repo> {
    pub(super) fn operations(&self) -> &[Operation] {
        match &self.fact {
            Fact::Merge { operations, .. } => operations,
            _ => self.operation.as_slice(),
        }
    }

    pub(super) fn prior_path(&self, path: &str) -> Option<String> {
        for operation in self.operations() {
            if let Operation::Move {
                source,
                destination,
            } = operation
                && below(path, destination)
            {
                return Some(format!("{source}{}", &path[destination.len()..]));
            }
        }
        if self
            .operations()
            .iter()
            .any(|op| matches!(op, Operation::Delete { source } if below(path, source)))
        {
            return None;
        }
        Some(path.to_owned())
    }

    // Conflict replay runs over admitted parents. Re-entering their merges
    // would recursively expand the entire graph for each new join.
    pub(super) fn read_parent(repo: &Repository, commit: git2::Commit<'repo>) -> Result<Self> {
        let fact = Envelope::read(&commit)?.fact;
        let operation = validate_completion(repo, &commit, &fact, &mut 100_000)?;
        Ok(Self {
            commit,
            fact,
            operation,
        })
    }

    pub(super) fn read(repo: &Repository, commit: git2::Commit<'repo>) -> Result<Self> {
        Self::read_with_budget(repo, commit, &mut 100_000)
    }

    fn read_with_budget(
        repo: &Repository,
        commit: git2::Commit<'repo>,
        remaining: &mut usize,
    ) -> Result<Self> {
        let fact = Envelope::read(&commit)?.fact;
        if matches!(fact, Fact::Merge { .. }) {
            super::sync_conflicts::apply::retention::addition::verify(repo, &commit)?;
        }
        let operation = validate_completion(repo, &commit, &fact, remaining)?;
        Ok(Self {
            commit,
            fact,
            operation,
        })
    }
}

fn validate_completion(
    repo: &Repository,
    commit: &git2::Commit<'_>,
    fact: &Fact,
    remaining: &mut usize,
) -> Result<Option<Operation>> {
    if let Some(operation) = super::history_records::direct_write(commit)? {
        if !matches!(fact, Fact::Change) {
            return Err(invalid());
        }
        super::tree_facts::validate_operation_tree(
            repo,
            commit.parent(0)?.tree_id(),
            commit.tree_id(),
            &operation,
            &[],
            remaining,
        )?;
        return Ok(Some(operation));
    }
    let Fact::Completed { boundary } = fact else {
        return Ok(None);
    };
    if commit.parent_count() != 1 || commit.parent_id(0)?.to_string() != *boundary {
        return Err(invalid());
    }
    let parent = commit.parent(0)?;
    let Fact::Boundary {
        operation,
        expected_tree,
        patches,
    } = Envelope::read(&parent)?.fact
    else {
        return Err(invalid());
    };
    if expected_tree != commit.tree_id().to_string() {
        return Err(invalid());
    }
    super::tree_facts::validate_operation_tree(
        repo,
        parent.tree_id(),
        commit.tree_id(),
        &operation,
        &patches,
        remaining,
    )?;
    Ok(Some(operation))
}

fn metadata_size(commit: &git2::Commit<'_>) -> Result<usize> {
    commit
        .raw_header_bytes()
        .len()
        .checked_add(commit.message_bytes().len())
        .ok_or_else(invalid)
}

fn visit_history<'repo>(
    repo: &'repo Repository,
    mut commit: git2::Commit<'repo>,
    mut budget: TraceBudget<'_>,
    mut visit: impl FnMut(HistoryCommit<'repo>, &mut usize) -> Result<()>,
) -> Result<()> {
    loop {
        budget.charge(&commit)?;
        let mut step = 100_000;
        let remaining = match &mut budget {
            TraceBudget::Single => &mut step,
            TraceBudget::Bulk { remaining, .. } => &mut **remaining,
        };
        let entry = HistoryCommit::read_with_budget(repo, commit, remaining)?;
        let parent = if entry.commit.parent_count() != 0 {
            Some(entry.commit.parent(0)?)
        } else {
            None
        };
        visit(entry, remaining)?;
        let Some(parent) = parent else {
            return Ok(());
        };
        commit = parent;
    }
}

#[cfg(test)]
pub(super) fn validated_history_from<'repo>(
    repo: &'repo Repository,
    commit: git2::Commit<'repo>,
    remaining: &mut usize,
) -> Result<Vec<HistoryCommit<'repo>>> {
    let mut commits = Vec::new();
    let mut metadata_remaining = MAX_METADATA;
    visit_history(
        repo,
        commit,
        TraceBudget::Bulk {
            remaining,
            metadata_remaining: &mut metadata_remaining,
            resume: false,
        },
        |entry, _| {
            commits.push(entry);
            Ok(())
        },
    )?;
    Ok(commits)
}

pub(super) enum Continuity {
    Present,
    Deleted,
    Missing,
    Uncertain,
}

pub(super) fn trace_step(
    current: &mut String,
    directory: bool,
    commit: &git2::Commit<'_>,
    fact: &Fact,
    next: Option<&Fact>,
    completed: Option<&Operation>,
) -> Result<Continuity> {
    if let Fact::Boundary { operation, .. } = fact {
        let paired = matches!(next, Some(Fact::Completed { boundary }) if boundary == &commit.id().to_string());
        return Ok(if !paired && operation.affects(current) {
            Continuity::Uncertain
        } else {
            Continuity::Present
        });
    }
    let operations = match fact {
        Fact::Completed { .. } => std::slice::from_ref(completed.ok_or_else(invalid)?),
        Fact::Merge { operations, .. } => operations.as_slice(),
        _ => &[],
    };
    // Merge sources all name entries in the first parent. A destination
    // must not be interpreted again as another operation's source.
    for operation in operations {
        match operation {
            Operation::Move {
                source,
                destination,
            } if below(current, source) => {
                *current = format!("{destination}{}", &current[source.len()..]);
                break;
            }
            Operation::Delete { source } if below(current, source) => {
                return Ok(Continuity::Deleted);
            }
            _ => {}
        }
    }
    match commit.tree()?.get_path(Path::new(current)) {
        Ok(entry) if supported_mode(entry.filemode(), directory) => Ok(Continuity::Present),
        Ok(_) => Ok(Continuity::Missing),
        Err(error) if error.code() == git2::ErrorCode::NotFound => Ok(Continuity::Missing),
        Err(error) => Err(error.into()),
    }
}

fn supported_mode(mode: i32, directory: bool) -> bool {
    if directory {
        mode == 0o040000
    } else {
        matches!(mode, 0o100644 | 0o100755)
    }
}

impl ContentStore {
    pub(super) fn admit_lineage(&self) -> Result<()> {
        super::sync_apply::require_no_interrupted_apply(&self.history_dir)?;
        if self.repo.is_shallow()
            || self.history_dir.try_exists("shallow")?
            || self.history_dir.try_exists("info/grafts")?
            || self
                .repo
                .references_glob("refs/replace/*")?
                .next()
                .is_some()
        {
            return Err(invalid());
        }
        Ok(())
    }

    pub(super) fn validated_revision(&self, revision: &str) -> Result<git2::Commit<'_>> {
        self.admit_lineage()?;
        let commit = self.repo.find_commit(Oid::from_str(revision)?)?;
        // A plugin source commit can have the same envelope as an ordinary
        // file edit. Only file roots, never ODB membership, confer access.
        let belongs = |tip| -> Result<bool> {
            Ok(tip == commit.id() || self.repo.graph_descendant_of(tip, commit.id())?)
        };
        if !belongs(
            super::git_storage::file_head(&self.repo)?
                .peel_to_commit()?
                .id(),
        )? {
            let roots = super::git_snapshot::read_roots(&self.repo, &self.history_dir)?;
            let mut retained = false;
            for (_, tip) in roots.retained {
                if belongs(tip)? {
                    retained = true;
                    break;
                }
            }
            if !retained {
                return Err(invalid());
            }
        }
        completed_operation(&self.repo, &commit)?;
        Ok(commit)
    }

    // Local scans release each commit after the visitor returns. Bound one
    // revision at a time; callers retaining the entire graph use a shared budget.
    pub(super) fn visit_local_history<'repo>(
        &'repo self,
        visit: impl FnMut(HistoryCommit<'repo>, &mut usize) -> Result<()>,
    ) -> Result<()> {
        self.admit_lineage()?;
        visit_history(
            &self.repo,
            super::git_storage::file_head(&self.repo)?.peel_to_commit()?,
            TraceBudget::Single,
            visit,
        )
    }

    #[cfg(test)]
    pub(super) fn validated_history(&self) -> Result<Vec<HistoryCommit<'_>>> {
        self.validated_history_with_budget(&mut 100_000)
    }

    #[cfg(test)]
    pub(super) fn validated_history_with_budget(
        &self,
        remaining: &mut usize,
    ) -> Result<Vec<HistoryCommit<'_>>> {
        self.admit_lineage()?;
        validated_history_from(
            &self.repo,
            super::git_storage::file_head(&self.repo)?.peel_to_commit()?,
            remaining,
        )
    }

    /// Resolves a live Git-anchored path without decoding its bytes or writing history.
    /// UUID and historical references use `resolve_reference`. A continuity gap is
    /// an error; confirmed deletion or current absence returns `None`.
    pub fn resolve_reference_path(
        &self,
        reference: &crate::conversation_runtime::ContentReference,
    ) -> Result<Option<String>> {
        use crate::conversation_runtime::ContentReference;
        if !reference.validate() {
            return Err(invalid());
        }
        let ContentReference::Live {
            path,
            anchor_revision: anchor,
            ..
        } = reference
        else {
            return Err(invalid());
        };
        self.resolve_entry_path(path, anchor, false)
    }

    pub(super) fn resolve_entry_path(
        &self,
        path: &str,
        anchor: &str,
        directory: bool,
    ) -> Result<Option<String>> {
        self.resolve_path(path, anchor, directory, &mut TraceBudget::Single)
    }

    // A structural reversal can affect every child of a directory. Replay
    // the common suffix once, keeping the path of each original occupant.
    pub(super) fn verify_reversal_paths(
        &self,
        anchor: &str,
        paths: Vec<(String, bool)>,
    ) -> Result<()> {
        if let [(path, directory)] = paths.as_slice() {
            return match self.resolve_entry_path(path, anchor, *directory)? {
                Some(current) if current == *path => Ok(()),
                _ => Err(ContentError::InvalidReview),
            };
        }
        self.admit_lineage()?;
        if paths.is_empty()
            || paths.len() > MAX_ENTRIES
            || self.history_dir.try_exists(super::text_writes::INTENT)?
        {
            return Err(ContentError::InvalidReview);
        }
        for (path, _) in &paths {
            validate_path(path)?;
        }
        let active = super::git_storage::file_head(&self.repo)?.peel_to_commit()?;
        let mut current = paths.clone();
        let mut remaining = TRACE_WORK;
        let mut metadata_remaining = MAX_METADATA;
        let mut window = TraceBudget::Bulk {
            remaining: &mut remaining,
            metadata_remaining: &mut metadata_remaining,
            resume: true,
        };
        // A directory cannot be redirected through a retained file copy.
        if !matches!(
            trace_group(
                &self.repo,
                active,
                Oid::from_str(anchor)?,
                &mut current,
                &mut window
            )?,
            Trace::Present(())
        ) || current != paths
        {
            return Err(ContentError::InvalidReview);
        }
        for (path, directory) in paths {
            if self.present_entry(path, directory)?.is_none() {
                return Err(ContentError::InvalidReview);
            }
        }
        Ok(())
    }

    #[cfg(test)]
    pub(super) fn resolve_entry_path_with_budget(
        &self,
        path: &str,
        anchor: &str,
        directory: bool,
        remaining: &mut usize,
        metadata_remaining: &mut usize,
    ) -> Result<Option<String>> {
        self.resolve_path(
            path,
            anchor,
            directory,
            &mut TraceBudget::Bulk {
                remaining,
                metadata_remaining,
                resume: false,
            },
        )
    }

    fn resolve_path(
        &self,
        path: &str,
        anchor: &str,
        directory: bool,
        budget: &mut TraceBudget<'_>,
    ) -> Result<Option<String>> {
        self.admit_lineage()?;
        validate_path(path)?;
        if self.history_dir.try_exists(super::text_writes::INTENT)? {
            return Err(ContentError::History(
                "native.content.reference.moveUncertain".into(),
            ));
        }
        let anchor = Oid::from_str(anchor)?;
        let active = super::git_storage::file_head(&self.repo)?.peel_to_commit()?;
        let current = match trace_to(&self.repo, active.clone(), anchor, path, directory, budget)? {
            Trace::Present(path) => path,
            Trace::Absent => return Ok(None),
            Trace::Foreign if !directory => {
                let Some(path) = self.resolve_retained_copy(&active, anchor, path, budget)? else {
                    return Ok(None);
                };
                path
            }
            Trace::Foreign => return Err(invalid()),
        };
        self.present_entry(current, directory)
    }

    fn present_entry(&self, current: String, directory: bool) -> Result<Option<String>> {
        let (dir, name) = match self.parent(&current) {
            Ok(parent) => parent,
            Err(ContentError::Io(error)) if error.kind() == io::ErrorKind::NotFound => {
                return Ok(None);
            }
            Err(error) => return Err(error),
        };
        match dir.symlink_metadata(name) {
            Ok(metadata)
                if !metadata.is_symlink()
                    && (if directory {
                        metadata.is_dir()
                    } else {
                        metadata.is_file()
                    }) =>
            {
                Ok(Some(current))
            }
            Ok(_) => Err(invalid()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error.into()),
        }
    }

    pub(super) fn retained_source<'a>(
        &self,
        proofs: &'a super::git_snapshot::ResolvedAdditions,
        anchor: Oid,
    ) -> Result<Option<&'a crate::sync_git_snapshot::ResolvedAddition>> {
        let mut selected = None;
        for proof in proofs.values() {
            if proof.incoming_source != anchor
                && !self
                    .repo
                    .graph_descendant_of(proof.incoming_source, anchor)?
            {
                continue;
            }
            // An inner merge can also reach the anchor through its second
            // parent. Cross the innermost first-parent bridge first.
            let mut cursor = self.repo.find_commit(proof.incoming_source)?;
            while cursor.id() != anchor && cursor.parent_count() != 0 {
                cursor = cursor.parent(0)?;
            }
            if cursor.id() != anchor {
                continue;
            }
            if selected.replace(proof).is_some() {
                return Err(invalid());
            }
        }

        Ok(selected)
    }

    fn resolve_retained_copy(
        &self,
        active: &git2::Commit<'_>,
        anchor: Oid,
        path: &str,
        budget: &mut TraceBudget<'_>,
    ) -> Result<Option<String>> {
        let proofs = self.resolved_additions_for_references()?;
        let mut anchor = anchor;
        let mut path = path.to_owned();
        // A retained input can itself be a prior resolution. Cross only a
        // unique verified bridge at a time; do not infer identity from bytes.
        for _ in 0..proofs.len() {
            let proof = self.retained_source(&proofs, anchor)?.ok_or_else(invalid)?;
            let source = self.repo.find_commit(proof.incoming_source)?;
            let source_path = match trace_to(&self.repo, source, anchor, &path, false, budget)? {
                Trace::Foreign => return Err(invalid()),
                Trace::Absent => return Ok(None),
                Trace::Present(path) => path,
            };
            path = if let Some(copy) = proof
                .copies
                .iter()
                .find(|copy| copy.incoming_source_path == source_path)
            {
                copy.copy_path.clone()
            } else {
                let Some(projected) = super::sync_conflicts::apply::retention::incoming_path(
                    &self.repo,
                    proof.local_predecessor,
                    proof.incoming_source,
                    &source_path,
                )?
                else {
                    return Ok(None);
                };
                projected
            };
            anchor = proof.projection;
            match trace_to(&self.repo, active.clone(), anchor, &path, false, budget)? {
                Trace::Foreign => continue,
                Trace::Absent => return Ok(None),
                Trace::Present(path) => return Ok(Some(path)),
            }
        }
        Err(invalid())
    }
}

enum Trace<T = String> {
    Present(T),
    Absent,
    Foreign,
}

const TRACE_WORK: usize = 100_000;

enum TraceBudget<'a> {
    Single,
    Bulk {
        remaining: &'a mut usize,
        metadata_remaining: &'a mut usize,
        resume: bool,
    },
}

impl TraceBudget<'_> {
    fn charge(&mut self, commit: &git2::Commit<'_>) -> Result<()> {
        self.consume(1, metadata_size(commit)?)
    }

    fn consume(&mut self, units: usize, bytes: usize) -> Result<()> {
        if units > TRACE_WORK || bytes > MAX_METADATA {
            return Err(invalid());
        }
        if let Self::Bulk {
            remaining,
            metadata_remaining,
            resume,
        } = self
        {
            if *resume && (**remaining < units || **metadata_remaining < bytes) {
                std::thread::yield_now();
                **remaining = TRACE_WORK;
                **metadata_remaining = MAX_METADATA;
            }
            **remaining = remaining.checked_sub(units).ok_or_else(invalid)?;
            **metadata_remaining = metadata_remaining.checked_sub(bytes).ok_or_else(invalid)?;
        }
        Ok(())
    }

    fn read<'repo>(
        &mut self,
        repo: &Repository,
        commit: git2::Commit<'repo>,
    ) -> Result<HistoryCommit<'repo>> {
        match self {
            Self::Single => HistoryCommit::read(repo, commit),
            Self::Bulk {
                remaining,
                resume: false,
                ..
            } => HistoryCommit::read_with_budget(repo, commit, remaining),
            Self::Bulk { resume: true, .. } => {
                // A single proof must fit a full step even at a group boundary.
                let mut available = TRACE_WORK;
                let entry = HistoryCommit::read_with_budget(repo, commit, &mut available)?;
                self.consume(TRACE_WORK - available, metadata_size(&entry.commit)?)?;
                Ok(entry)
            }
        }
    }
}

// Git links children to parents. Keep evenly spaced tips while walking backwards,
// then expand one interval at a time to replay changes in chronological order.
pub(super) struct ForwardRange {
    tips: Vec<Oid>,
    stride: usize,
    len: usize,
}

impl ForwardRange {
    pub(super) fn new() -> Self {
        Self {
            tips: Vec::new(),
            stride: 1,
            len: 0,
        }
    }

    pub(super) fn push(&mut self, id: Oid) -> Result<()> {
        const MAX_TIPS: usize = 1024;
        if self.len.is_multiple_of(self.stride) {
            if self.tips.len() == MAX_TIPS {
                for i in 0..MAX_TIPS / 2 {
                    self.tips[i] = self.tips[2 * i];
                }
                self.tips.truncate(MAX_TIPS / 2);
                self.stride = self.stride.checked_mul(2).ok_or_else(invalid)?;
            }
            self.tips.push(id);
        }
        self.len = self.len.checked_add(1).ok_or_else(invalid)?;
        Ok(())
    }

    pub(super) fn visit(
        self,
        repo: &Repository,
        visit: &mut impl FnMut(Oid) -> Result<()>,
    ) -> Result<()> {
        for (index, mut id) in self.tips.into_iter().enumerate().rev() {
            let count = self.stride.min(self.len - index * self.stride);
            if count == 1 {
                visit(id)?;
            } else {
                let mut group = Self::new();
                group.push(id)?;
                for _ in 1..count {
                    id = repo.find_commit(id)?.parent_id(0)?;
                    group.push(id)?;
                }
                group.visit(repo, visit)?;
            }
        }
        Ok(())
    }
}

fn trace_to(
    repo: &Repository,
    commit: git2::Commit<'_>,
    anchor: Oid,
    path: &str,
    directory: bool,
    budget: &mut TraceBudget<'_>,
) -> Result<Trace> {
    let mut paths = [(path.to_owned(), directory)];
    Ok(
        match trace_group(repo, commit, anchor, &mut paths, budget)? {
            Trace::Present(()) => {
                let [(path, _)] = paths;
                Trace::Present(path)
            }
            Trace::Absent => Trace::Absent,
            Trace::Foreign => Trace::Foreign,
        },
    )
}

fn trace_group(
    repo: &Repository,
    mut commit: git2::Commit<'_>,
    anchor: Oid,
    paths: &mut [(String, bool)],
    budget: &mut TraceBudget<'_>,
) -> Result<Trace<()>> {
    let mut descendants = ForwardRange::new();
    let mut trace = loop {
        budget.charge(&commit)?;
        if commit.id() == anchor {
            let entry = budget.read(repo, commit)?;
            if matches!(entry.fact, Fact::Boundary { .. }) {
                return Err(invalid());
            }
            let tree = entry.commit.tree()?;
            budget.consume(paths.len(), 0)?;
            for (path, directory) in paths.iter() {
                let selected = tree.get_path(Path::new(path))?;
                if !supported_mode(selected.filemode(), *directory) {
                    return Err(invalid());
                }
            }
            break Trace::Present(());
        }
        descendants.push(commit.id())?;
        match commit.parent_count() {
            0 => break Trace::Foreign,
            1 | 2 => commit = commit.parent(0)?,
            _ => return Err(invalid()),
        }
    };

    let path_count = paths.len();
    let mut checked_tree = None;
    let mut previous = None;
    let mut advance = |entry: HistoryCommit<'_>, next: Option<&Fact>| -> Result<()> {
        if !matches!(trace, Trace::Present(())) {
            return Ok(());
        }
        // Repeated observations of an unchanged tree cannot change a path.
        // Operation evidence still applies even when the bytes did not change.
        if !matches!(
            entry.fact,
            Fact::Boundary { .. } | Fact::Completed { .. } | Fact::Merge { .. }
        ) && checked_tree == Some(entry.commit.tree_id())
        {
            return Ok(());
        }
        if !matches!(entry.fact, Fact::Boundary { .. }) {
            checked_tree = Some(entry.commit.tree_id());
        }
        for (current, directory) in paths.iter_mut() {
            match trace_step(
                current,
                *directory,
                &entry.commit,
                &entry.fact,
                next,
                entry.operation.as_ref(),
            )? {
                Continuity::Present => {}
                Continuity::Deleted | Continuity::Missing => {
                    trace = Trace::Absent;
                    break;
                }
                Continuity::Uncertain => {
                    return Err(ContentError::History(
                        "native.content.reference.moveUncertain".into(),
                    ));
                }
            }
        }
        Ok(())
    };
    descendants.visit(repo, &mut |id| {
        let commit = repo.find_commit(id)?;
        budget.consume(path_count, 0)?;
        let entry = budget.read(repo, commit)?;
        if let Some(older) = previous.take() {
            advance(older, Some(&entry.fact))?;
        }
        previous = Some(entry);
        Ok(())
    })?;
    if let Some(last) = previous {
        advance(last, None)?;
    }
    Ok(trace)
}
