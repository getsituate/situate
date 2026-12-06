use super::*;
use std::path::Component;

impl Storage {
    pub fn with_ios_device_store(self, path: &Path, documents: &Path) -> Result<Self, String> {
        let mut storage = self.with_device_store(path)?;
        let relative = storage
            .location
            .strip_prefix(documents)
            .ok()
            .filter(|path| {
                path.components()
                    .all(|part| matches!(part, Component::Normal(_)))
            })
            .ok_or(ASSOCIATION_REQUIRED)?;
        let documents_path = Path::new("Documents").join(relative);
        storage.ios_association = Some(Path::new("ios-documents").join(relative));
        let bindings = storage.bindings()?;
        if storage
            .legacy_ios_identity(&bindings, documents, &documents_path)?
            .is_some()
        {
            let _lock = storage.lock_ios_association_migration()?;
            let mut bindings = storage.bindings()?;
            if let Some(id) = storage.legacy_ios_identity(&bindings, documents, &documents_path)? {
                bindings
                    .locations
                    .insert(id, storage.association_location().to_owned());
                storage.save_bindings(bindings)?;
            }
        }
        Ok(storage)
    }

    fn lock_ios_association_migration(&self) -> Result<StorageLock, String> {
        let file = self.device()?.lock_file("associations.lock")?;
        let deadline = Instant::now() + Duration::from_secs(1);
        loop {
            match file.try_lock() {
                Ok(()) => return Ok(StorageLock(file)),
                Err(TryLockError::WouldBlock) => {
                    let remaining = deadline.saturating_duration_since(Instant::now());
                    if remaining.is_zero() {
                        return Err("native.ai.storage.busy".into());
                    }
                    std::thread::sleep(Duration::from_millis(5).min(remaining));
                }
                Err(TryLockError::Error(_)) => return Err(ERROR.into()),
            }
        }
    }

    fn legacy_ios_identity(
        &self,
        bindings: &Binding,
        documents: &Path,
        documents_path: &Path,
    ) -> Result<Option<String>, String> {
        let matching = |predicate: &dyn Fn(&Path) -> bool| {
            let mut matches = bindings
                .locations
                .iter()
                .filter(|(_, location)| predicate(location));
            let first = matches.next();
            if matches.next().is_some() {
                return Err(INVALID.to_owned());
            }
            Ok(first.map(|(id, _)| id.clone()))
        };
        if matching(&|location| location == self.association_location())?.is_some() {
            return Ok(None);
        }
        let exact = matching(&|location| location == self.location)?;
        if exact.is_some() {
            return Ok(exact);
        }
        let Some(containers) = container_parent(documents) else {
            return Ok(None);
        };
        // Ambiguous old records stay unbound so the user can connect again without replacing them.
        Ok(matching(&|location| {
            let Ok(tail) = location.strip_prefix(containers) else {
                return false;
            };
            let mut parts = tail.components();
            matches!(parts.next(), Some(Component::Normal(id)) if container_id(id))
                && parts.as_path() == documents_path
        })
        .unwrap_or(None))
    }
}

fn container_parent(documents: &Path) -> Option<&Path> {
    let container = documents.parent()?;
    let parent = container.parent()?;
    (documents.is_absolute()
        && documents.file_name()? == "Documents"
        && container_id(container.file_name()?)
        && parent.ends_with("Containers/Data/Application"))
    .then_some(parent)
}

fn container_id(name: &std::ffi::OsStr) -> bool {
    name.to_str()
        .is_some_and(|id| id.len() == 36 && uuid::Uuid::parse_str(id).is_ok())
}
