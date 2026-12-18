use super::*;
use observation::FileStamp;

/// The latest verified file selection for one live workspace. Drop it on close.
/// It holds no writer lock and is not evidence that the working files are current.
#[derive(Default)]
pub struct GitHistoryBasis(Option<Prefix>);

struct Prefix {
    workspace: PathBuf,
    binding: Arc<CaptureBinding>,
    storage: Arc<Storage>,
    roots: GitHistoryRoots,
    tree: Oid,
    state: ValidationState,
    range: Arc<ObjectRange>,
    deleted: Arc<DeletedPreimages>,
    working: Arc<WorkingStamps>,
}

impl GitHistoryBasis {
    pub(super) fn remember_working_files(&mut self, working: &Arc<WorkingStamps>) {
        if let Some(prefix) = &mut self.0 {
            prefix.working = Arc::clone(working);
        }
    }
}

#[derive(Default)]
pub(super) struct Verified {
    pub range: Arc<ObjectRange>,
    pub deleted: Arc<DeletedPreimages>,
    pub working: Arc<WorkingStamps>,
    pub storage: Option<Arc<Storage>>,
}

pub(super) fn select(
    source: &HistorySource<'_>,
    workspace: &Path,
    binding: &Arc<CaptureBinding>,
    roots: &GitHistoryRoots,
    mut basis: Option<&mut GitHistoryBasis>,
) -> Result<Verified> {
    let previous = basis.as_mut().and_then(|basis| basis.0.take());
    let storage = if basis.is_some() {
        Storage::read(
            source.history,
            previous.as_ref().map(|p| p.storage.as_ref()),
        )?
        .map(Arc::new)
    } else {
        None
    };
    let mut verified = Verified::default();
    let mut state = ValidationState::default();
    let mut start = 0;
    let mut reused = false;
    if let Some(prefix) = previous
        && prefix.workspace == workspace
        && prefix.binding == *binding
        && prefix.roots.retained == roots.retained
        && let Some(storage) = &storage
        && storage.extends(&prefix.storage, prefix.range.ids.iter())
    {
        state = prefix.state;
        verified.range = prefix.range;
        verified.deleted = prefix.deleted;
        verified.working = prefix.working;
        start = verified.range.ids.len();
        // All side branches are pinned by the same ordered references and
        // immutable storage. Only the extension of the active chain is new.
        reused = roots.active == prefix.roots.active
            || validate_indexed(
                source.repo,
                &GitHistoryRoots {
                    active: roots.active,
                    retained: vec![],
                },
                Some(Arc::make_mut(&mut verified.deleted)),
                Arc::make_mut(&mut verified.range),
                &mut state,
                Some((prefix.roots.active, prefix.tree)),
            )?
            .is_some();
    }
    if !reused {
        state = ValidationState::default();
        verified = Verified::default();
        start = 0;
        validate_indexed(
            source.repo,
            roots,
            Some(Arc::make_mut(&mut verified.deleted)),
            Arc::make_mut(&mut verified.range),
            &mut state,
            None,
        )?
        .ok_or_else(invalid)?;
    }
    let range = &verified.range;
    if let Some(basis) = basis
        && range.largest <= NETWORK_PREFLIGHT_CAPS.object_bytes
    {
        verify_objects(source.repo, &range.ids[start..])?;
        let Some(storage) = storage else {
            return Ok(verified);
        };
        verified.storage = Some(Arc::clone(&storage));
        basis.0 = Some(Prefix {
            workspace: workspace.to_owned(),
            binding: Arc::clone(binding),
            storage,
            roots: roots.clone(),
            tree: source.repo.find_commit(roots.active)?.tree_id(),
            state,
            range: Arc::clone(range),
            deleted: Arc::clone(&verified.deleted),
            working: Arc::default(),
        });
    }
    Ok(verified)
}

// Header checks alone cannot establish that an old blob is safe to reuse.
pub(super) fn verify_objects(repo: &Repository, ids: &[Oid]) -> Result<()> {
    let database = repo.odb()?;
    let mut window = ValidationWindow::default();
    for &id in ids {
        #[cfg(test)]
        HASH_READS.set(HASH_READS.get() + 1);
        let object = database.read(id)?;
        window.charge(object.data().len())?;
        if Oid::hash_object(object.kind(), object.data())? != id {
            return Err(invalid());
        }
    }
    Ok(())
}

// A loose object can shadow a packed object. Only new, unrelated loose names
// may appear between captures; pack changes require a fresh validation.
#[derive(PartialEq, Eq)]
pub(super) struct Storage {
    objects: same_file::Handle,
    config: FileStamp,
    loose: BTreeMap<u8, Arc<BTreeMap<Oid, FileStamp>>>,
    packs: BTreeMap<std::ffi::OsString, FileStamp>,
}

impl Storage {
    fn read(history: &Dir, previous: Option<&Self>) -> Result<Option<Self>> {
        let config = FileStamp::read(&history.symlink_metadata("config")?)?;
        if !config.reusable(&config) {
            return Ok(None);
        }
        let objects = child_dir(history, "objects")?;
        let mut storage = Self {
            objects: dir_identity(&objects)?,
            config,
            loose: BTreeMap::new(),
            packs: BTreeMap::new(),
        };
        // A local ODB spans many packs. Recheck every stamp in bounded work
        // windows and retain only one copy of each unchanged fanout directory.
        let mut window = sync_conflicts::Window::<4096>::default();
        for entry in objects.entries()? {
            let entry = entry?;
            let Ok(name) = entry.file_name().into_string() else {
                return Ok(None);
            };
            if crate::ignored_files::git_artifact(&entry)? {
                continue;
            }
            if !entry.file_type()?.is_dir()
                || !(matches!(name.as_str(), "pack" | "info") || hex(&name, 2))
            {
                return Ok(None);
            }
            let mut fanout = BTreeMap::new();
            for file in child_dir(&objects, &name)?.entries()? {
                window.step();
                let file = file?;
                let filename = file.file_name();
                let suffix = filename.to_str().filter(|s| hex(s, 38));
                if suffix.is_none() && crate::ignored_files::git_artifact(&file)? {
                    continue;
                }
                if !file.file_type()?.is_file() {
                    return Ok(None);
                }
                let stamp = FileStamp::read(&file.metadata()?)?;
                if !stamp.reusable(&stamp) {
                    return Ok(None);
                }
                if name == "pack" {
                    storage.packs.insert(filename, stamp);
                } else {
                    let Some(suffix) = suffix.filter(|_| name != "info") else {
                        return Ok(None);
                    };
                    let id = Oid::from_str(&format!("{name}{suffix}"))?;
                    if fanout.insert(id, stamp).is_some() {
                        return Ok(None);
                    }
                }
            }
            if let Some((id, _)) = fanout.first_key_value() {
                let prefix = id.as_bytes()[0];
                let prior = previous.and_then(|old| old.loose.get(&prefix));
                let stamps = match prior {
                    Some(old) if **old == fanout => Arc::clone(old),
                    _ => Arc::new(fanout),
                };
                if storage.loose.insert(prefix, stamps).is_some() {
                    return Ok(None);
                }
            }
        }
        Ok(Some(storage))
    }

    fn contains_loose(&self, id: &Oid) -> bool {
        self.loose
            .get(&id.as_bytes()[0])
            .is_some_and(|files| files.contains_key(id))
    }

    pub(super) fn extends<'a>(
        &self,
        old: &Self,
        mut protected: impl Iterator<Item = &'a Oid>,
    ) -> bool {
        if self.objects != old.objects || self.config != old.config || self.packs != old.packs {
            return false;
        }
        let mut added = self.loose.len() != old.loose.len();
        for (prefix, known) in &old.loose {
            let Some(current) = self.loose.get(prefix) else {
                return false;
            };
            if Arc::ptr_eq(known, current) {
                continue;
            }
            if !known
                .iter()
                .all(|(id, stamp)| current.get(id) == Some(stamp))
            {
                return false;
            }
            added |= current.len() != known.len();
        }
        old.packs.is_empty()
            || !added
            || protected.all(|id| old.contains_loose(id) || !self.contains_loose(id))
    }

    pub(super) fn matches(&self, history: &Dir, selection: &GitHistorySelection) -> Result<bool> {
        // Receive imports new objects before its final worktree and ref check.
        Ok(Self::read(history, Some(self))?.is_some_and(|current| {
            current.extends(
                self,
                selection
                    .range
                    .ids
                    .iter()
                    .chain(selection.plugin_objects.iter()),
            )
        }))
    }
}

fn hex(text: &str, len: usize) -> bool {
    text.len() == len && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

#[cfg(test)]
thread_local! {
    pub(super) static WORKING_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    pub(super) static HASH_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    pub(super) static VISITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    pub(super) static BEFORE_RECHECK: std::cell::Cell<Option<Box<dyn FnOnce()>>> = const { std::cell::Cell::new(None) };
}
