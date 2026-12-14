use super::*;
use appearance::Accent;

struct Fixture {
    _temp: tempfile::TempDir,
    registry: PathBuf,
    device: PathBuf,
    old: PathBuf,
    new: PathBuf,
    plan: SetupMove,
}

impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().canonicalize().unwrap();
        let registry = base.join("workspaces.json");
        let device = base.join("device");
        fs::create_dir(&device).unwrap();
        let location = create_for_first_day(&base, "Original").unwrap();
        let old = PathBuf::from(&location.handle);
        fs::write(old.join("note.md"), b"retained").unwrap();
        let mut data = Registry::default();
        data.opened(location.clone(), true);
        data.save(&registry).unwrap();
        fs::create_dir(base.join("Chosen")).unwrap();
        let new = base.join("Chosen").join("New name");
        let handle = new.to_str().unwrap().to_owned();
        let target = Location {
            kind: "path".into(),
            id: format!("path:{handle}"),
            name: "New name".into(),
            display: handle.clone(),
            handle,
        };
        let plan = SetupMove::plan(&location, &target, &old, Accent::Sky, None).unwrap();
        Self {
            _temp: temp,
            registry,
            device,
            old,
            new,
            plan,
        }
    }

    fn storage(&self, path: &Path) -> Storage {
        Storage::open(path, "test")
            .unwrap()
            .with_device_store(&self.device)
            .unwrap()
    }

    fn publish(&mut self) -> Result<(), String> {
        self.plan.publish(
            &self.old,
            self.new.parent().unwrap(),
            self.storage(&self.old),
            &self.registry,
        )
    }

    fn recover(&self) -> Result<(), String> {
        let mut registry = Registry::load(&self.registry)?;
        SetupMove::pending(&self.registry)?.unwrap().reconcile(
            &self.old,
            &self.new,
            &mut registry,
            &self.registry,
            || Ok(self.storage(&self.new)),
        )
    }
}

#[test]
fn setup_move_reopens_one_workspace_after_interrupted_publication() {
    let mut f = Fixture::new();
    let identity = crate::workspace_identity::read(&f.old).unwrap();
    f.publish().unwrap();
    assert!(!f.old.exists());
    f.recover().unwrap();
    assert_eq!(fs::read(f.new.join("note.md")).unwrap(), b"retained");
    assert_eq!(crate::workspace_identity::read(&f.new).unwrap(), identity);
    assert_eq!(
        appearance::Storage::open(&f.new)
            .unwrap()
            .snapshot()
            .unwrap()
            .accent,
        Accent::Sky
    );
    let data = Registry::load(&f.registry).unwrap();
    assert_eq!(data.known, vec![inspect(&f.new).unwrap()]);
    assert_eq!(data.restore, data.known);
    assert!(SetupMove::pending(&f.registry).unwrap().is_none());
}

#[test]
fn setup_move_preserves_source_and_never_replaces_an_existing_destination() {
    let mut f = Fixture::new();
    fs::create_dir(&f.new).unwrap();
    assert_eq!(f.publish().unwrap_err(), "native.workspace.folder.exists");
    assert!(f.old.join("note.md").exists());
    assert_eq!(fs::read_dir(&f.new).unwrap().count(), 0);
    assert!(SetupMove::pending(&f.registry).unwrap().is_none());
}

#[test]
fn setup_move_abandoned_before_rename_keeps_the_old_registry() {
    let f = Fixture::new();
    f.plan.record(&f.registry).unwrap();
    f.recover().unwrap();
    assert_eq!(
        Registry::load(&f.registry).unwrap().known,
        vec![inspect(&f.old).unwrap()]
    );
    assert!(SetupMove::pending(&f.registry).unwrap().is_none());
}

#[test]
fn setup_move_does_not_associate_a_replacement_at_the_new_path() {
    let mut f = Fixture::new();
    f.publish().unwrap();
    let displaced = f.new.with_file_name("displaced");
    fs::rename(&f.new, &displaced).unwrap();
    create_for_first_day(f.new.parent().unwrap(), "New name").unwrap();
    assert!(f.recover().is_err());
    assert!(SetupMove::pending(&f.registry).unwrap().is_some());
    assert_eq!(Registry::load(&f.registry).unwrap().known[0], f.plan.source);
    assert!(displaced.join("note.md").exists());
}

#[test]
fn setup_move_rejects_stale_appearance_edits() {
    let f = Fixture::new();
    appearance::Storage::open(&f.old)
        .unwrap()
        .update(Accent::Cobalt, None)
        .unwrap();
    assert!(
        matches!(SetupMove::plan(&f.plan.source,&f.plan.target,&f.old,Accent::Sky,None),Err(e) if e=="native.appearance.changed")
    );
}
