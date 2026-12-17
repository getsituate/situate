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
}

#[derive(Default)]
pub(super) struct Verified {
    pub range: Arc<ObjectRange>,
    pub deleted: Arc<DeletedPreimages>,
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
        Storage::read(source.history)?.map(Arc::new)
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
        && storage.extends(&prefix.storage, &prefix.range)
    {
        state = prefix.state;
        verified.range = prefix.range;
        verified.deleted = prefix.deleted;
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
        // Header checks alone cannot establish that an old blob is safe to reuse.
        let database = source.repo.odb()?;
        let mut window = ValidationWindow::default();
        for &id in &range.ids[start..] {
            let object = database.read(id)?;
            window.charge(object.data().len())?;
            if Oid::hash_object(object.kind(), object.data())? != id {
                return Err(invalid());
            }
        }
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
        });
    }
    Ok(verified)
}

// A loose object can shadow a packed object. Only new, unrelated loose names
// may appear between captures; pack changes require a fresh validation.
#[derive(PartialEq, Eq)]
pub(super) struct Storage {
    objects: same_file::Handle,
    config: FileStamp,
    loose: HashMap<Oid, FileStamp>,
    packs: BTreeMap<std::ffi::OsString, FileStamp>,
}

impl Storage {
    fn read(history: &Dir) -> Result<Option<Self>> {
        let config = FileStamp::read(&history.symlink_metadata("config")?)?;
        if !config.reusable(&config) {
            return Ok(None);
        }
        let objects = child_dir(history, "objects")?;
        let mut storage = Self {
            objects: dir_identity(&objects)?,
            config,
            loose: HashMap::new(),
            packs: BTreeMap::new(),
        };
        for entry in objects.entries()? {
            let entry = entry?;
            let Ok(name) = entry.file_name().into_string() else {
                return Ok(None);
            };
            if !entry.file_type()?.is_dir()
                || !(matches!(name.as_str(), "pack" | "info") || hex(&name, 2))
            {
                return Ok(None);
            }
            for file in child_dir(&objects, &name)?.entries()? {
                let file = file?;
                if storage.loose.len() + storage.packs.len()
                    >= NETWORK_PREFLIGHT_CAPS.objects as usize
                    || !file.file_type()?.is_file()
                {
                    return Ok(None);
                }
                let stamp = FileStamp::read(&file.metadata()?)?;
                if !stamp.reusable(&stamp) {
                    return Ok(None);
                }
                if name == "pack" {
                    storage.packs.insert(file.file_name(), stamp);
                } else {
                    let Ok(suffix) = file.file_name().into_string() else {
                        return Ok(None);
                    };
                    if name == "info" || !hex(&suffix, 38) {
                        return Ok(None);
                    }
                    let id = Oid::from_str(&format!("{name}{suffix}"))?;
                    storage.loose.insert(id, stamp);
                }
            }
        }
        Ok(Some(storage))
    }

    fn extends(&self, old: &Self, range: &ObjectRange) -> bool {
        self.objects == old.objects
            && self.config == old.config
            && self.packs == old.packs
            && old
                .loose
                .iter()
                .all(|(id, stamp)| self.loose.get(id) == Some(stamp))
            && (old.packs.is_empty()
                || old.loose.len() == self.loose.len()
                || range
                    .ids
                    .iter()
                    .all(|id| old.loose.contains_key(id) || !self.loose.contains_key(id)))
    }

    pub(super) fn matches(&self, history: &Dir, range: &ObjectRange) -> Result<bool> {
        // Receive imports new objects before its final worktree and ref check.
        Ok(Self::read(history)?.is_some_and(|current| current.extends(self, range)))
    }
}

fn hex(text: &str, len: usize) -> bool {
    text.len() == len && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

#[cfg(test)]
thread_local! {
    pub(super) static VISITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    pub(super) static BEFORE_RECHECK: std::cell::Cell<Option<Box<dyn FnOnce()>>> = const { std::cell::Cell::new(None) };
}
