use super::*;
use crate::{
    content::Draft,
    sync_git_snapshot::{stage_local_history, stage_projected_addition},
    sync_pack::StagedPack,
};
use std::{
    cell::{Cell, RefCell},
    fs,
    path::Path,
};

thread_local! {
    #[cfg(any(target_os = "macos", windows))]
    pub(super) static STAGING_BYTES: Cell<Option<u64>> = const { Cell::new(None) };
    static COLLISION: RefCell<Option<&'static str>> = const { RefCell::new(None) };
    static INTERRUPT_AFTER_REF: Cell<bool> = const { Cell::new(false) };
    static WRITE_AT_RETIREMENT: Cell<bool> = const { Cell::new(false) };
    static DIRECTORY_RACE: Cell<Option<DirectoryRace>> = const { Cell::new(None) };
}

#[derive(Clone, Copy)]
enum DirectoryRace {
    OccupyAlias,
    OccupyAtRename,
    ReplaceParent,
    StagedIdentity,
    PublishedIdentity,
    PublishedChildIdentity,
    RecreateRemovedFile,
    ExtraStageFile,
    Draft,
}

pub(super) fn after_ref() -> Result<()> {
    if INTERRUPT_AFTER_REF.replace(false) {
        return Err(io::Error::other("interrupted apply").into());
    }
    Ok(())
}

pub(super) fn before_retirement(parent: &Dir, name: &str) {
    if WRITE_AT_RETIREMENT.replace(false) {
        parent.write(name, b"External save at adoption").unwrap();
    }
}

pub(super) fn before_rename(root: &Dir, name: &str) {
    COLLISION.with(|target| {
        if *target.borrow() == Some(name) {
            target.take();
            root.write(name, b"external work").unwrap();
        }
    });
    match DIRECTORY_RACE.get() {
        Some(DirectoryRace::OccupyAtRename) => {
            DIRECTORY_RACE.take();
            root.create_dir(name).unwrap();
        }
        Some(DirectoryRace::ReplaceParent) => {
            DIRECTORY_RACE.take();
            let replacement = root.rename("existing", root, "former");
            if cfg!(windows) {
                assert_eq!(replacement.unwrap_err().raw_os_error(), Some(32));
                root.write(name, b"external work").unwrap();
                return;
            }
            replacement.unwrap();
            root.create_dir("existing").unwrap();
            root.write("existing/local.md", b"racing edit").unwrap();
        }
        _ => {}
    }
}

pub(super) fn before_addition(store: &mut ContentStore, stage: &str) {
    match DIRECTORY_RACE.take() {
        Some(DirectoryRace::OccupyAlias) => {
            store.root.create_dir("PROJECT").unwrap();
            store
                .root
                .write("PROJECT/unrelated.txt", b"local work")
                .unwrap();
        }
        Some(DirectoryRace::StagedIdentity) => replace_directory(&store.history_dir, stage),
        Some(DirectoryRace::ExtraStageFile) => {
            store
                .history_dir
                .write(format!("{stage}/.DS_Store"), b"untracked")
                .unwrap();
        }
        Some(DirectoryRace::Draft) => store.stage_draft(&descendant_draft()).unwrap(),
        race => DIRECTORY_RACE.set(race),
    }
}

pub(super) fn after_addition(store: &ContentStore, name: &str) {
    match DIRECTORY_RACE.take() {
        Some(DirectoryRace::RecreateRemovedFile) => {
            store.root.write("original.md", b"recreated").unwrap();
        }
        Some(DirectoryRace::PublishedIdentity) => replace_directory(&store.root, name),
        Some(DirectoryRace::PublishedChildIdentity) => {
            let path = format!("{name}/nested/entry.md");
            store
                .root
                .rename(&path, &store.root, ".situate-write-detached")
                .unwrap();
            store.root.write(path, b"incoming text").unwrap();
        }
        _ => {}
    }
}

fn replace_directory(parent: &Dir, name: &str) {
    parent.rename(name, parent, "detached").unwrap();
    parent.create_dir_all(format!("{name}/nested")).unwrap();
    parent
        .write(format!("{name}/nested/entry.md"), b"incoming text")
        .unwrap();
    parent.write(format!("{name}/data.bin"), [0, 0xff]).unwrap();
}

const LIMIT: u64 = 1024 * 1024;

struct Copies {
    local: tempfile::TempDir,
    incoming: tempfile::TempDir,
    private: tempfile::TempDir,
    writer: ContentStore,
    other: ContentStore,
}

impl Copies {
    fn new() -> Self {
        let local = tempfile::tempdir().unwrap();
        let incoming = tempfile::tempdir().unwrap();
        let private = tempfile::tempdir().unwrap();
        for root in [&local, &incoming] {
            fs::create_dir(root.path().join(".situate")).unwrap();
            fs::write(root.path().join("original.md"), b"same bytes").unwrap();
            fs::create_dir(root.path().join("existing")).unwrap();
            fs::write(root.path().join("existing/local.md"), b"existing bytes").unwrap();
            fs::write(root.path().join("existing/data.bin"), [0, 1]).unwrap();
        }
        let writer = ContentStore::open(local.path()).unwrap();
        copy_directory(
            &local.path().join(".situate/history.git"),
            &incoming.path().join(".situate/history.git"),
        );
        let other = ContentStore::open(incoming.path()).unwrap();
        assert_eq!(tip(&writer), tip(&other));
        Self {
            local,
            incoming,
            private,
            writer,
            other,
        }
    }

    fn local_selection(&self) -> GitHistorySelection {
        self.writer
            .select_git_history(self.local.path(), self.private.path())
            .unwrap()
    }

    fn recorded_selection(&self) -> GitHistorySelection {
        crate::content::GitHistoryReader::open(self.local.path())
            .unwrap()
            .select_recorded_history_with_basis(self.private.path(), &mut Default::default())
            .unwrap()
    }

    fn add_incoming_directory(&mut self) {
        let root = self.incoming.path().join("project");
        fs::create_dir_all(root.join("nested")).unwrap();
        fs::write(root.join("nested/entry.md"), b"incoming text").unwrap();
        fs::write(root.join("data.bin"), [0, 0xff]).unwrap();
        self.other.record_external_changes().unwrap();
    }

    fn stage_incoming(&self) -> (StagedPack, GitHistoryRoots) {
        let capture = self
            .other
            .capture_git_history(self.incoming.path(), self.private.path(), LIMIT)
            .unwrap();
        let roots = capture.roots.clone();
        (
            stage_local_history(capture, self.private.path(), LIMIT).unwrap(),
            roots,
        )
    }
}

fn copy_directory(from: &Path, to: &Path) {
    fs::create_dir(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_directory(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), target).unwrap();
        }
    }
}

fn tip(store: &ContentStore) -> Oid {
    store.repo.refname_to_id(ACTIVE_REF).unwrap()
}

fn prepare_copy<'a>(
    local: &'a GitHistorySelection,
    stage: &'a StagedPack,
    roots: &GitHistoryRoots,
) -> ApplyResult<FileIntegration<'a>> {
    prepare(
        local,
        Repository::open_bare(stage.repository().path()).unwrap(),
        roots,
        None,
    )
}

#[cfg(any(target_os = "macos", windows))]
#[test]
fn insufficient_staging_space_leaves_the_tip_and_working_files_retryable() {
    let mut copies = Copies::new();
    copies.add_incoming_directory();
    let local = copies.local_selection();
    let (incoming, roots) = copies.stage_incoming();
    let prepare = || prepare_copy(&local, &incoming, &roots).unwrap();
    STAGING_BYTES.set(Some(u64::MAX));
    assert!(matches!(
        prepare().apply(&mut copies.writer),
        Err(ApplyError::Content(ContentError::Io(e))) if e.kind() == io::ErrorKind::StorageFull
    ));
    assert_eq!(tip(&copies.writer), local.roots().active);
    assert!(!is_interrupted(&copies.writer.history_dir).unwrap());
    assert!(!copies.local.path().join("project").exists());
    prepare().apply(&mut copies.writer).unwrap();
    assert_eq!(tip(&copies.writer), roots.active);
}

#[test]
fn one_addition_in_a_wide_directory_preserves_all_existing_entries() {
    let source = tempfile::tempdir().unwrap();
    let repo = Repository::init_bare(source.path()).unwrap();
    let blob = repo.blob(b"original").unwrap();
    let mut builder = repo.treebuilder(None).unwrap();
    for index in 0..50_000 {
        builder
            .insert(format!("file-{index}"), blob, 0o100644)
            .unwrap();
    }
    let before = repo.find_tree(builder.write().unwrap()).unwrap();
    let added = repo.blob(b"added").unwrap();
    builder.insert("new", added, 0o100644).unwrap();
    let collect = |id| {
        let after = repo.find_tree(id).unwrap();
        let mut changes = Changes::default();
        collect_additions(
            &repo,
            &before,
            &after,
            "",
            &mut changes,
            &mut Default::default(),
        )?;
        Ok::<_, ApplyError>(changes.additions)
    };
    let additions = collect(builder.write().unwrap()).unwrap();
    assert_eq!(additions.len(), 1);
    assert!(matches!(additions["new"], Addition::File(id) if id == added));
    builder.insert("file-9999", added, 0o100644).unwrap();
    assert!(matches!(
        collect(builder.write().unwrap()),
        Err(ApplyError::Unsupported)
    ));
}

#[test]
fn adds_incoming_files_with_original_anchors_without_touching_local_files_or_drafts() {
    let mut copies = Copies::new();
    let base = copies.writer.read_text("original.md").unwrap();
    let draft = Draft {
        path: "original.md".into(),
        base: Some(base),
        text: "pending local edit".into(),
    };
    copies.writer.stage_draft(&draft).unwrap();
    let original = copies.local.path().join("original.md");
    let identity = same_file::Handle::from_path(&original).unwrap();
    let old_anchor = copies
        .writer
        .capture_reference("synthetic", "original.md", None)
        .unwrap();
    copies
        .other
        .create_text("incoming.md", "from another device")
        .unwrap();
    let new_anchor = copies
        .other
        .capture_reference("synthetic", "incoming.md", None)
        .unwrap();
    let local = copies.local_selection();
    let (incoming, roots) = copies.stage_incoming();
    prepare_copy(&local, &incoming, &roots)
        .unwrap()
        .apply(&mut copies.writer)
        .unwrap();

    drop(copies.writer);
    let reopened = ContentStore::open(copies.local.path()).unwrap();
    assert_eq!(tip(&reopened), roots.active);
    assert_eq!(fs::read(&original).unwrap(), b"same bytes");
    assert_eq!(same_file::Handle::from_path(&original).unwrap(), identity);
    assert_eq!(reopened.drafts().unwrap(), vec![draft]);
    assert_eq!(
        reopened
            .resolve_reference_path(&old_anchor)
            .unwrap()
            .as_deref(),
        Some("original.md")
    );
    assert_eq!(
        reopened
            .resolve_reference(&new_anchor)
            .unwrap()
            .unwrap()
            .2
            .text,
        "from another device"
    );
    assert!(!is_interrupted(&reopened.history_dir).unwrap());
}

#[test]
fn receives_the_latest_version_of_a_file_created_and_edited_between_exchanges() {
    let mut copies = Copies::new();
    let path = "new-note.md";
    copies.other.create_text(path, "").unwrap();
    let created = tip(&copies.other).to_string();
    let base = copies.other.read_text(path).unwrap();
    copies.other.save(path, &base, "Seed").unwrap();
    let first_edit = tip(&copies.other).to_string();
    let base = copies.other.read_text(path).unwrap();
    copies.other.save(path, &base, "Seeds.\n").unwrap();
    let anchor = copies
        .other
        .capture_reference("synthetic", path, None)
        .unwrap();

    let local = copies.local_selection();
    let (incoming, roots) = copies.stage_incoming();
    prepare_copy(&local, &incoming, &roots)
        .unwrap()
        .apply(&mut copies.writer)
        .unwrap();

    drop(copies.writer);
    let root = copies.local.path();
    let reopened = ContentStore::open(root).unwrap();
    assert_eq!(tip(&reopened), roots.active);
    assert_eq!(fs::read(root.join(path)).unwrap(), b"Seeds.\n");
    assert_eq!(reopened.read_revision(path, &created).unwrap(), b"");
    assert_eq!(reopened.read_revision(path, &first_edit).unwrap(), b"Seed");
    assert_eq!(
        reopened.resolve_reference_path(&anchor).unwrap().as_deref(),
        Some(path)
    );
    assert!(
        !root
            .join(".situate/history.git/sync-retained-files-v1")
            .exists()
    );
}

#[test]
fn publishes_a_complete_new_directory_with_the_original_nested_anchor() {
    let mut copies = Copies::new();
    copies.add_incoming_directory();
    let anchor = copies
        .other
        .capture_reference("synthetic", "project/nested/entry.md", None)
        .unwrap();
    let local = copies.local_selection();
    let (incoming, roots) = copies.stage_incoming();
    prepare_copy(&local, &incoming, &roots)
        .unwrap()
        .apply(&mut copies.writer)
        .unwrap();

    drop(copies.writer);
    let root = copies.local.path();
    let reopened = ContentStore::open(root).unwrap();
    assert_eq!(tip(&reopened), roots.active);
    assert_eq!(fs::read(root.join("original.md")).unwrap(), b"same bytes");
    assert_eq!(fs::read(root.join("project/data.bin")).unwrap(), [0, 0xff]);
    assert_eq!(
        reopened.resolve_reference(&anchor).unwrap().unwrap().2.text,
        "incoming text"
    );
    assert!(!is_interrupted(&reopened.history_dir).unwrap());
}

#[test]
fn rejects_a_directory_that_changes_on_the_suffix() {
    let mut copies = Copies::new();
    copies.add_incoming_directory();
    copies
        .other
        .create_text("project/later.md", "another entry")
        .unwrap();
    let local = copies.local_selection();
    let (incoming, roots) = copies.stage_incoming();
    assert!(matches!(
        prepare_copy(&local, &incoming, &roots),
        Err(ApplyError::Unsupported)
    ));
    assert!(!copies.local.path().join("project").exists());
}

#[test]
fn adds_a_file_inside_an_existing_directory_without_replacing_its_siblings() {
    let mut copies = Copies::new();
    let path = "existing/next.md";
    copies.other.create_text(path, "another entry").unwrap();
    let reference = copies
        .other
        .capture_reference("synthetic", path, None)
        .unwrap();
    let local = copies.local_selection();
    let (incoming, roots) = copies.stage_incoming();
    prepare_copy(&local, &incoming, &roots)
        .unwrap()
        .apply(&mut copies.writer)
        .unwrap();
    drop(copies.writer);
    let reopened = ContentStore::open(copies.local.path()).unwrap();
    assert_eq!(tip(&reopened), roots.active);
    assert_eq!(
        fs::read(copies.local.path().join("existing/local.md")).unwrap(),
        b"existing bytes"
    );
    assert_eq!(
        reopened
            .resolve_reference(&reference)
            .unwrap()
            .unwrap()
            .2
            .text,
        "another entry"
    );
}

#[test]
fn a_late_parent_replacement_or_name_collision_keeps_existing_files_and_does_not_publish() {
    for replace_parent in [false, true] {
        let mut copies = Copies::new();
        let path = "existing/next.md";
        copies.other.create_text(path, "incoming bytes").unwrap();
        let local = copies.local_selection();
        let (incoming, roots) = copies.stage_incoming();
        let prepared = prepare_copy(&local, &incoming, &roots).unwrap();
        if replace_parent {
            DIRECTORY_RACE.set(Some(DirectoryRace::ReplaceParent));
        } else {
            COLLISION.set(Some(path));
        }
        assert!(matches!(
            prepared.apply(&mut copies.writer),
            Err(ApplyError::Interrupted)
        ));
        assert_eq!(tip(&copies.writer), local.roots().active);
        let root = copies.local.path();
        if replace_parent && !cfg!(windows) {
            assert_eq!(
                fs::read(root.join("existing/local.md")).unwrap(),
                b"racing edit"
            );
            assert_eq!(
                fs::read(root.join("former/local.md")).unwrap(),
                b"existing bytes"
            );
            assert!(!root.join(path).exists());
            assert!(!root.join("former/next.md").exists());
        } else {
            assert!(!root.join("former").exists());
            assert_eq!(fs::read(root.join(path)).unwrap(), b"external work");
            assert_eq!(
                fs::read(root.join("existing/local.md")).unwrap(),
                b"existing bytes"
            );
        }
    }
}

fn resolved_pair() -> (Copies, ValidatedGitHistory) {
    let mut copies = Copies::new();
    let path = "original.md";
    for (store, text) in [
        (&mut copies.writer, "Local edit"),
        (&mut copies.other, "Incoming edit"),
    ] {
        let base = store.read_text(path).unwrap();
        store.save(path, &base, text).unwrap();
    }
    let resolution = stage_pair(&copies);
    (copies, resolution)
}

fn stage_pair(copies: &Copies) -> ValidatedGitHistory {
    let parent = copies.private.path();
    let local = stage_local_history(
        copies.local_selection().export(LIMIT).unwrap(),
        parent,
        LIMIT,
    )
    .unwrap();
    let remote = stage_projected_addition(
        copies
            .other
            .capture_git_history(copies.incoming.path(), parent, LIMIT)
            .unwrap(),
        parent,
        LIMIT,
    )
    .unwrap();
    stage_file_resolution(&local, &remote, "Conflict copy", parent).unwrap()
}

#[test]
fn both_devices_adopt_one_conflict_copy_and_keep_their_own_reference_lineage() {
    let (mut copies, resolution) = resolved_pair();
    let path = "original.md";
    let conflict = "original (Conflict copy).md";
    let original = copies
        .writer
        .capture_reference("synthetic", path, None)
        .unwrap();
    let incoming = copies
        .other
        .capture_reference("synthetic", path, None)
        .unwrap();
    let mut editor = fs::OpenOptions::new()
        .write(true)
        .open(copies.incoming.path().join(path))
        .unwrap();
    let selection = copies.local_selection();
    prepare_fast_forward(&selection, &resolution)
        .unwrap()
        .apply(&mut copies.writer)
        .unwrap();
    copies
        .writer
        .create_text("further.md", "An additional change")
        .unwrap();
    let latest = stage_projected_addition(
        copies
            .writer
            .capture_git_history(copies.local.path(), copies.private.path(), LIMIT)
            .unwrap(),
        copies.private.path(),
        LIMIT,
    )
    .unwrap();
    let peer = copies
        .other
        .select_git_history(copies.incoming.path(), copies.private.path())
        .unwrap();
    let (plan, _) = prepare_resolved_addition(&peer, &latest).unwrap();
    plan.apply(&mut copies.other).unwrap();
    for (store, root) in [
        (&copies.writer, copies.local.path()),
        (&copies.other, copies.incoming.path()),
    ] {
        assert_eq!(tip(store), latest.roots().active);
        assert_eq!(
            fs::read(root.join("further.md")).unwrap(),
            b"An additional change"
        );
        assert_eq!(fs::read(root.join(path)).unwrap(), b"Local edit");
        assert_eq!(fs::read(root.join(conflict)).unwrap(), b"Incoming edit");
        assert_eq!(
            store.resolve_reference_path(&original).unwrap().as_deref(),
            Some(path)
        );
        assert_eq!(
            store.resolve_reference_path(&incoming).unwrap().as_deref(),
            Some(conflict)
        );
        assert_eq!(
            store
                .capture_git_history(root, copies.private.path(), LIMIT)
                .unwrap()
                .roots,
            *latest.roots()
        );
    }
    editor.set_len(0).unwrap();
    editor
        .write_all(b"Later edit through the open handle")
        .unwrap();
    assert_eq!(
        fs::read(copies.incoming.path().join(conflict)).unwrap(),
        b"Later edit through the open handle"
    );
    assert_eq!(
        fs::read(copies.incoming.path().join(path)).unwrap(),
        b"Local edit"
    );
}

#[test]
fn competing_file_renames_keep_each_devices_version_and_anchor() {
    let mut copies = Copies::new();
    let local_path = "Schedule.md";
    let incoming_path = "Calendar.md";
    let conflict_path = "Schedule (Conflict copy).md";
    let mut anchors = Vec::new();
    for (store, path, text) in [
        (&mut copies.writer, local_path, "Local schedule"),
        (&mut copies.other, incoming_path, "Incoming schedule"),
    ] {
        store.move_entry("original.md", path).unwrap();
        let base = store.read_text(path).unwrap();
        store.save(path, &base, text).unwrap();
        anchors.push(store.capture_reference("synthetic", path, None).unwrap());
    }
    let staged = stage_pair(&copies);
    prepare_fast_forward(&copies.local_selection(), &staged)
        .unwrap()
        .apply(&mut copies.writer)
        .unwrap();
    let peer = copies
        .other
        .select_git_history(copies.incoming.path(), copies.private.path())
        .unwrap();
    let (plan, _) = prepare_resolved_addition(&peer, &staged).unwrap();
    plan.apply(&mut copies.other).unwrap();
    for root in [copies.local.path(), copies.incoming.path()] {
        let reopened = if root == copies.local.path() {
            &copies.writer
        } else {
            &copies.other
        };
        assert_eq!(fs::read(root.join(local_path)).unwrap(), b"Local schedule");
        assert_eq!(
            fs::read(root.join(conflict_path)).unwrap(),
            b"Incoming schedule"
        );
        assert!(!root.join(incoming_path).exists());
        assert_eq!(
            reopened
                .resolve_reference_path(&anchors[0])
                .unwrap()
                .as_deref(),
            Some(local_path)
        );
        assert_eq!(
            reopened
                .resolve_reference_path(&anchors[1])
                .unwrap()
                .as_deref(),
            Some(conflict_path)
        );
    }
}

#[test]
fn a_binary_conflict_in_an_existing_directory_preserves_both_raw_files() {
    let mut copies = Copies::new();
    let original = "existing/data.bin";
    let sibling = "existing/data (Conflict copy).bin";
    for (root, store, bytes) in [
        (copies.local.path(), &mut copies.writer, [0, 0xf1]),
        (copies.incoming.path(), &mut copies.other, [0, 0x7f]),
    ] {
        fs::write(root.join(original), bytes).unwrap();
        store.record_external_changes().unwrap();
    }
    let resolution = stage_pair(&copies);
    prepare_fast_forward(&copies.local_selection(), &resolution)
        .unwrap()
        .apply(&mut copies.writer)
        .unwrap();
    let peer = copies
        .other
        .select_git_history(copies.incoming.path(), copies.private.path())
        .unwrap();
    let (plan, _) = prepare_resolved_addition(&peer, &resolution).unwrap();
    plan.apply(&mut copies.other).unwrap();
    for root in [copies.local.path(), copies.incoming.path()] {
        assert_eq!(fs::read(root.join(original)).unwrap(), [0, 0xf1]);
        assert_eq!(fs::read(root.join(sibling)).unwrap(), [0, 0x7f]);
    }
}

#[test]
fn clean_merge_converges_with_both_anchors_and_accepts_a_later_write() {
    let mut copies = Copies::new();
    let path = "original.md";
    let common = "first\ncommon\ncommon\nlast\n";
    let local = "local\ncommon\ncommon\nlast\n";
    let remote = "first\ncommon\ncommon\nremote\n";
    let merged = "local\ncommon\ncommon\nremote\n";
    let base = copies.other.read_text(path).unwrap();
    copies.other.save(path, &base, common).unwrap();
    let selection = copies.local_selection();
    let (incoming, roots) = copies.stage_incoming();
    prepare_copy(&selection, &incoming, &roots)
        .unwrap()
        .apply(&mut copies.writer)
        .unwrap();
    for (store, text) in [(&mut copies.writer, local), (&mut copies.other, remote)] {
        let base = store.read_text(path).unwrap();
        store.save(path, &base, text).unwrap();
    }
    let first = copies
        .writer
        .capture_reference("synthetic", path, None)
        .unwrap();
    let second = copies
        .other
        .capture_reference("synthetic", path, None)
        .unwrap();
    let result = stage_pair(&copies);
    prepare_fast_forward(&copies.local_selection(), &result)
        .unwrap()
        .apply(&mut copies.writer)
        .unwrap();
    let peer = copies
        .other
        .select_git_history(copies.incoming.path(), copies.private.path())
        .unwrap();
    let (plan, proof) = prepare_resolved_addition(&peer, &result).unwrap();
    assert!(proof.copies.is_empty());
    assert_eq!(proof.writes, [path]);
    plan.apply(&mut copies.other).unwrap();

    let base = copies.other.read_text(path).unwrap();
    assert_eq!(base.text, merged);
    assert_eq!(copies.writer.read_text(path).unwrap().text, merged);
    copies.other.save(path, &base, "Later change").unwrap();
    let selection = copies.local_selection();
    let (incoming, roots) = copies.stage_incoming();
    prepare_copy(&selection, &incoming, &roots)
        .unwrap()
        .apply(&mut copies.writer)
        .unwrap();
    for (store, root) in [
        (copies.writer, copies.local.path()),
        (copies.other, copies.incoming.path()),
    ] {
        drop(store);
        let reopened = ContentStore::open(root).unwrap();
        assert_eq!(reopened.read_text(path).unwrap().text, "Later change");
        for anchor in [&first, &second] {
            assert_eq!(
                reopened.resolve_reference_path(anchor).unwrap().as_deref(),
                Some(path)
            );
        }
        assert_eq!(tip(&reopened), roots.active);
    }
}

#[test]
fn a_task_conflict_has_distinct_task_ids_and_preserves_the_original_editor_inode() {
    let mut copies = Copies::new();
    let id = "83901d28-121a-4f08-a0c5-406aad7c7c17";
    let path = "original.md";
    let copy = "original (Conflict copy).md";
    let text = |title| format!("- [ ] {title} <!-- situate-task-id: {id} -->\n");
    for (root, store, title) in [
        (copies.local.path(), &mut copies.writer, "Local task"),
        (copies.incoming.path(), &mut copies.other, "Incoming task"),
    ] {
        fs::write(root.join(path), text(title)).unwrap();
        store.record_external_changes().unwrap();
    }
    let anchor = copies
        .other
        .capture_reference("synthetic", path, None)
        .unwrap();
    let mut editor = fs::OpenOptions::new()
        .write(true)
        .open(copies.incoming.path().join(path))
        .unwrap();
    let stage = stage_pair(&copies);
    prepare_fast_forward(&copies.local_selection(), &stage)
        .unwrap()
        .apply(&mut copies.writer)
        .unwrap();
    let peer = copies
        .other
        .select_git_history(copies.incoming.path(), copies.private.path())
        .unwrap();
    let (plan, _) = prepare_resolved_addition(&peer, &stage).unwrap();
    plan.apply(&mut copies.other).unwrap();
    let parsed = |root: &Path| {
        crate::metadata::inspect_tasks(&fs::read_to_string(root.join(copy)).unwrap()).unwrap()
    };
    let task = parsed(copies.local.path());
    assert_eq!(task.len(), 1);
    assert_eq!(task[0].text, "Incoming task");
    assert_ne!(task[0].id, id);
    assert_eq!(task, parsed(copies.incoming.path()));
    assert_eq!(
        fs::read_to_string(copies.incoming.path().join(path)).unwrap(),
        text("Local task")
    );
    assert_eq!(
        copies
            .other
            .resolve_reference_path(&anchor)
            .unwrap()
            .as_deref(),
        Some(copy)
    );
    let archived = retained_version(copies.incoming.path());
    assert_eq!(
        fs::read_to_string(&archived).unwrap(),
        text("Incoming task")
    );
    editor.set_len(0).unwrap();
    editor
        .write_all(text("Later external edit").as_bytes())
        .unwrap();
    assert_eq!(
        fs::read_to_string(archived).unwrap(),
        text("Later external edit")
    );
    assert_eq!(task, parsed(copies.incoming.path()));
}

#[test]
fn adopting_a_resolution_does_not_replace_a_racing_copy_occupant() {
    let (mut copies, resolution) = resolved_pair();
    let peer = copies
        .other
        .select_git_history(copies.incoming.path(), copies.private.path())
        .unwrap();
    let conflict = "original (Conflict copy).md";
    COLLISION.set(Some(conflict));
    assert!(matches!(
        prepare_resolved_addition(&peer, &resolution)
            .unwrap()
            .0
            .apply(&mut copies.other),
        Err(ApplyError::Interrupted)
    ));
    assert_eq!(tip(&copies.other), peer.roots().active);
    assert_eq!(
        fs::read(copies.incoming.path().join("original.md")).unwrap(),
        b"Incoming edit"
    );
    assert_eq!(
        fs::read(copies.incoming.path().join(conflict)).unwrap(),
        b"external work"
    );
}

#[test]
fn bounds_total_pinned_entries_across_all_new_subtrees_before_writing() {
    // Two roots and two nested directories plus 124 files exactly fit 128 pins.
    for (second_file_count, fits) in [(62, true), (63, false)] {
        let mut copies = Copies::new();
        for (name, count) in [("first", 62), ("second", second_file_count)] {
            let folder = copies.incoming.path().join(name).join("nested");
            fs::create_dir_all(&folder).unwrap();
            for index in 0..count {
                fs::write(folder.join(format!("entry-{index}.md")), b"shared bytes").unwrap();
            }
        }
        copies.other.record_external_changes().unwrap();
        let local = copies.local_selection();
        let (incoming, roots) = copies.stage_incoming();
        let prepared = prepare_copy(&local, &incoming, &roots);
        if fits {
            prepared.unwrap().apply(&mut copies.writer).unwrap();
            assert_eq!(tip(&copies.writer), roots.active);
            for name in ["first", "second"] {
                assert_eq!(
                    fs::read(copies.local.path().join(name).join("nested/entry-61.md")).unwrap(),
                    b"shared bytes"
                );
            }
        } else {
            assert!(matches!(prepared, Err(ApplyError::Unsupported)));
            assert_eq!(tip(&copies.writer), local.roots().active);
            assert!(!copies.local.path().join("first").exists());
            assert!(!is_interrupted(&copies.writer.history_dir).unwrap());
            assert!(!copies.writer.history_dir.entries().unwrap().any(|entry| {
                entry
                    .unwrap()
                    .file_name()
                    .to_string_lossy()
                    .starts_with(".situate-write-")
            }));
        }
    }
}

fn descendant_draft() -> Draft {
    Draft {
        path: "PROJECT/new/location.md".into(),
        base: None,
        text: "local draft".into(),
    }
}

#[test]
fn descendant_draft_blocks_a_new_directory_even_if_not_present_in_the_incoming_tree() {
    let mut copies = Copies::new();
    copies.add_incoming_directory();
    let draft = descendant_draft();
    copies.writer.stage_draft(&draft).unwrap();
    let local = copies.local_selection();
    let (incoming, roots) = copies.stage_incoming();
    assert!(matches!(
        prepare_copy(&local, &incoming, &roots)
            .unwrap()
            .apply(&mut copies.writer),
        Err(ApplyError::Stale)
    ));
    assert_eq!(copies.writer.drafts().unwrap(), vec![draft]);
    assert!(!copies.local.path().join("project").exists());
    assert!(!is_interrupted(&copies.writer.history_dir).unwrap());
}

fn interrupted_directory_apply(race: DirectoryRace) -> Copies {
    let mut copies = Copies::new();
    copies.add_incoming_directory();
    let local = copies.local_selection();
    let (incoming, roots) = copies.stage_incoming();
    DIRECTORY_RACE.set(Some(race));
    assert!(matches!(
        prepare_copy(&local, &incoming, &roots)
            .unwrap()
            .apply(&mut copies.writer),
        Err(ApplyError::Interrupted)
    ));
    assert_eq!(tip(&copies.writer), local.roots().active);
    assert!(is_interrupted(&copies.writer.history_dir).unwrap());
    assert!(copies.writer.repo.find_commit(roots.active).is_ok());
    copies
}

#[test]
fn late_directory_occupants_are_not_published_over_or_written_into() {
    let occupied = interrupted_directory_apply(DirectoryRace::OccupyAtRename);
    let root = occupied.local.path();
    assert!(fs::read_dir(root.join("project")).unwrap().next().is_none());
    drop(occupied.writer);
    assert!(ContentStore::open(root).is_err());

    let alias = interrupted_directory_apply(DirectoryRace::OccupyAlias);
    let root = alias.local.path();
    assert_eq!(
        fs::read(root.join("PROJECT/unrelated.txt")).unwrap(),
        b"local work"
    );
    assert!(!root.join("project/nested").exists());
}

#[test]
fn a_late_descendant_draft_survives_without_publishing_the_directory() {
    let copies = interrupted_directory_apply(DirectoryRace::Draft);
    assert_eq!(copies.writer.drafts().unwrap(), vec![descendant_draft()]);
    assert!(!copies.local.path().join("project").exists());
}

#[test]
fn detects_identical_directory_replacements_on_both_sides_of_publication() {
    let staged = interrupted_directory_apply(DirectoryRace::StagedIdentity);
    assert!(!staged.local.path().join("project").exists());
    assert!(staged.writer.history_dir.is_dir("detached/nested"));

    let published = interrupted_directory_apply(DirectoryRace::PublishedIdentity);
    let root = published.local.path();
    for directory in ["project", "detached"] {
        assert_eq!(
            fs::read(root.join(directory).join("nested/entry.md")).unwrap(),
            b"incoming text"
        );
    }
}

#[test]
fn detects_an_identical_nested_file_replacement_before_advancing_history() {
    let copies = interrupted_directory_apply(DirectoryRace::PublishedChildIdentity);
    let root = copies.local.path();
    for path in ["project/nested/entry.md", ".situate-write-detached"] {
        assert_eq!(fs::read(root.join(path)).unwrap(), b"incoming text");
    }
}

#[test]
fn does_not_publish_untracked_files_from_the_private_stage() {
    let copies = interrupted_directory_apply(DirectoryRace::ExtraStageFile);
    assert!(!copies.local.path().join("project").exists());
}

#[test]
fn a_written_ref_does_not_make_an_interrupted_apply_successful() {
    let mut copies = Copies::new();
    copies.add_incoming_directory();
    copies
        .other
        .create_text("incoming.md", "from another device")
        .unwrap();
    let local = copies.local_selection();
    let (incoming, roots) = copies.stage_incoming();
    INTERRUPT_AFTER_REF.set(true);
    let apply = prepare_copy(&local, &incoming, &roots).unwrap();
    assert!(matches!(
        apply.apply(&mut copies.writer),
        Err(ApplyError::Interrupted)
    ));
    assert_eq!(tip(&copies.writer), roots.active);
    assert!(
        copies
            .writer
            .select_git_history(copies.local.path(), copies.private.path())
            .is_err()
    );
    drop(copies.writer);
    let root = copies.local.path();
    assert_eq!(
        fs::read(root.join("incoming.md")).unwrap(),
        b"from another device"
    );
    assert_eq!(
        fs::read(root.join("project/nested/entry.md")).unwrap(),
        b"incoming text"
    );
    assert_eq!(
        fs::read_to_string(root.join(".situate/history.git").join(INTENT)).unwrap(),
        format!("{}\n{}\n", local.roots().active, roots.active)
    );
    assert!(ContentStore::open(root).is_err());
}

fn retained_version(root: &Path) -> std::path::PathBuf {
    let mut entries =
        fs::read_dir(root.join(".situate/history.git/sync-retained-files-v1")).unwrap();
    let version = entries.next().unwrap().unwrap().path().join("previous");
    assert!(entries.next().is_none());
    version
}

#[test]
fn recorded_receive_leaves_external_siblings_out_of_the_installed_version() {
    let mut copies = Copies::new();
    let path = "existing/local.md";
    let base = copies.other.read_text(path).unwrap();
    copies.other.save(path, &base, "Incoming").unwrap();
    copies.add_incoming_directory();
    let (incoming, roots) = copies.stage_incoming();
    let strict = copies.local_selection();
    let root = copies.local.path();
    fs::write(root.join("existing/data.bin"), b"external").unwrap();
    fs::remove_file(root.join("original.md")).unwrap();
    assert!(
        prepare_copy(&strict, &incoming, &roots)
            .unwrap()
            .apply(&mut copies.writer)
            .is_err()
    );
    let local = copies.recorded_selection();
    prepare_copy(&local, &incoming, &roots)
        .unwrap()
        .apply(&mut copies.writer)
        .unwrap();
    assert_eq!(copies.recorded_selection().roots(), &roots);
    assert_eq!(fs::read(root.join(path)).unwrap(), b"Incoming");
    assert_eq!(
        fs::read(root.join("project/nested/entry.md")).unwrap(),
        b"incoming text"
    );
    assert_eq!(
        fs::read(root.join("existing/data.bin")).unwrap(),
        b"external"
    );
    assert!(!root.join("original.md").exists());
    assert!(
        copies
            .writer
            .select_git_history(root, copies.private.path())
            .is_err()
    );
}

#[test]
fn recorded_merge_rechecks_deleted_paths_before_advancing_history() {
    let mut copies = Copies::new();
    copies.writer.create_text("ours.md", "local").unwrap();
    copies.other.delete_entry("original.md").unwrap();
    copies.other.create_text("theirs.md", "incoming").unwrap();
    let stage = stage_pair(&copies);
    let local = copies.recorded_selection();
    let path = copies.local.path().join("original.md");
    fs::write(&path, "external").unwrap();
    let plan = prepare_fast_forward(&local, &stage).unwrap();
    assert!(matches!(
        plan.apply(&mut copies.writer),
        Err(ApplyError::Stale)
    ));
    assert_eq!(fs::read(&path).unwrap(), b"external");
    assert!(!is_interrupted(&copies.writer.history_dir).unwrap());

    fs::write(&path, "same bytes").unwrap();
    let plan = prepare_fast_forward(&local, &stage).unwrap();
    DIRECTORY_RACE.set(Some(DirectoryRace::RecreateRemovedFile));
    assert!(matches!(
        plan.apply(&mut copies.writer),
        Err(ApplyError::Interrupted)
    ));
    assert_eq!(tip(&copies.writer), local.roots().active);
    assert_eq!(fs::read(path).unwrap(), b"recreated");
    assert_eq!(
        fs::read(retained_version(copies.local.path())).unwrap(),
        b"same bytes"
    );
    assert!(copies.writer.git_selection_is_current(&local).is_err());
}

#[test]
fn competing_preimages_block_the_whole_receive_before_intent() {
    let mut copies = Copies::new();
    let path = "original.md";
    let base = copies.other.read_text(path).unwrap();
    copies.other.save(path, &base, "Incoming").unwrap();
    copies.add_incoming_directory();
    let (incoming, roots) = copies.stage_incoming();
    let local = copies.recorded_selection();
    let root = copies.local.path();
    let mut reject = || {
        let plan = prepare_copy(&local, &incoming, &roots).unwrap();
        assert!(matches!(
            plan.apply(&mut copies.writer),
            Err(ApplyError::Stale)
        ));
        assert_eq!(tip(&copies.writer), local.roots().active);
        assert!(!is_interrupted(&copies.writer.history_dir).unwrap());
    };
    fs::write(root.join(path), b"external").unwrap();
    reject();
    assert_eq!(fs::read(root.join(path)).unwrap(), b"external");
    assert!(!root.join("project").exists());
    fs::remove_file(root.join(path)).unwrap();
    reject();
    assert!(!root.join(path).exists());
    fs::write(root.join(path), b"same bytes").unwrap();
    fs::create_dir(root.join("PROJECT")).unwrap();
    reject();
    assert_eq!(fs::read(root.join(path)).unwrap(), b"same bytes");
    assert!(root.join("PROJECT").is_dir());
}

#[test]
fn proven_existing_file_edit_installs_and_keeps_late_writes_through_the_old_handle() {
    let mut copies = Copies::new();
    let root = copies.local.path();
    let path = "original.md";
    let anchor = copies
        .writer
        .capture_reference("synthetic", path, None)
        .unwrap();
    let mut editor = fs::OpenOptions::new()
        .write(true)
        .open(root.join(path))
        .unwrap();
    let base = copies.other.read_text(path).unwrap();
    copies.other.save(path, &base, "New version").unwrap();
    let local = copies.local_selection();
    let (incoming, roots) = copies.stage_incoming();
    prepare_copy(&local, &incoming, &roots)
        .unwrap()
        .apply(&mut copies.writer)
        .unwrap();
    let old = retained_version(root);
    assert_eq!(fs::read(&old).unwrap(), b"same bytes");
    let selection = copies.local_selection();
    assert_eq!(*selection.roots(), roots);
    drop(copies.writer);
    let reopened = ContentStore::open(root).unwrap();
    editor.set_len(0).unwrap();
    editor
        .write_all(b"Untouched editor's later change")
        .unwrap();
    assert_eq!(fs::read(&old).unwrap(), b"Untouched editor's later change");
    assert_eq!(fs::read(root.join(path)).unwrap(), b"New version");
    assert_eq!(
        reopened.resolve_reference(&anchor).unwrap().unwrap().2.text,
        "New version"
    );
    assert!(matches!(
        reopened.select_git_history(root, copies.private.path()),
        Err(ContentError::History(key)) if key == "native.content.history.syncRetainedFileChanged"
    ));
}

#[test]
fn a_save_after_checking_the_preimage_stops_integration_without_losing_the_save() {
    let mut copies = Copies::new();
    let path = "original.md";
    let base = copies.other.read_text(path).unwrap();
    copies.other.save(path, &base, "New version").unwrap();
    let local = copies.local_selection();
    let (incoming, roots) = copies.stage_incoming();
    let plan = prepare_copy(&local, &incoming, &roots).unwrap();
    WRITE_AT_RETIREMENT.set(true);
    assert!(matches!(
        plan.apply(&mut copies.writer),
        Err(ApplyError::Interrupted)
    ));
    assert_eq!(tip(&copies.writer), local.roots().active);
    let root = copies.local.path();
    assert_eq!(
        fs::read(retained_version(root)).unwrap(),
        b"External save at adoption"
    );
    drop(copies.writer);
    assert!(
        matches!(ContentStore::open(root), Err(ContentError::History(key))
        if key == "native.content.history.syncApplyInterrupted")
    );
}

#[test]
fn a_late_occupant_during_a_verified_write_is_not_replaced() {
    let mut copies = Copies::new();
    let path = "original.md";
    let base = copies.other.read_text(path).unwrap();
    copies.other.save(path, &base, "New version").unwrap();
    let local = copies.local_selection();
    let (incoming, roots) = copies.stage_incoming();
    let plan = prepare_copy(&local, &incoming, &roots).unwrap();
    COLLISION.set(Some(path));
    assert!(matches!(
        plan.apply(&mut copies.writer),
        Err(ApplyError::Interrupted)
    ));
    assert_eq!(tip(&copies.writer), local.roots().active);
    let root = copies.local.path();
    assert_eq!(fs::read(root.join(path)).unwrap(), b"external work");
    assert_eq!(fs::read(retained_version(root)).unwrap(), b"same bytes");
}

mod merges;

#[test]
fn matching_tree_does_not_authorize_delete_and_reuse() {
    let mut copies = Copies::new();
    copies.other.delete_entry("original.md").unwrap();
    copies
        .other
        .create_text("original.md", "same bytes")
        .unwrap();
    copies
        .other
        .create_text("next.md", "additional entry")
        .unwrap();
    let local = copies.local_selection();
    let (incoming, roots) = copies.stage_incoming();
    assert!(matches!(
        prepare_copy(&local, &incoming, &roots),
        Err(ApplyError::Unsupported)
    ));
    assert_eq!(tip(&copies.writer), local.roots().active);
    assert!(!copies.local.path().join("next.md").exists());
}

#[test]
fn diverged_history_does_not_integrate_even_with_disjoint_changes() {
    let mut copies = Copies::new();
    copies.writer.create_text("local.md", "local").unwrap();
    copies.other.create_text("incoming.md", "incoming").unwrap();
    let local = copies.local_selection();
    let (incoming, roots) = copies.stage_incoming();
    assert!(matches!(
        prepare_copy(&local, &incoming, &roots),
        Err(ApplyError::Unsupported)
    ));
    assert_eq!(
        fs::read(copies.local.path().join("local.md")).unwrap(),
        b"local"
    );
    assert!(!copies.local.path().join("incoming.md").exists());
}

#[test]
fn rejects_intervening_commit_and_pending_draft_at_incoming_path() {
    let mut copies = Copies::new();
    copies.other.create_text("incoming.md", "incoming").unwrap();
    let local = copies.local_selection();
    let (incoming, roots) = copies.stage_incoming();
    let draft = Draft {
        path: "incoming.md".into(),
        base: None,
        text: "local draft".into(),
    };
    copies.writer.stage_draft(&draft).unwrap();
    let apply = prepare_copy(&local, &incoming, &roots).unwrap();
    assert!(matches!(
        apply.apply(&mut copies.writer),
        Err(ApplyError::Stale)
    ));
    assert_eq!(copies.writer.drafts().unwrap(), vec![draft]);
    copies.writer.discard_draft("incoming.md").unwrap();
    copies.writer.create_text("later.md", "local edit").unwrap();
    let later = tip(&copies.writer);
    let apply = prepare_copy(&local, &incoming, &roots).unwrap();
    assert!(matches!(
        apply.apply(&mut copies.writer),
        Err(ApplyError::Stale)
    ));
    assert_eq!(tip(&copies.writer), later);
    assert!(!copies.local.path().join("incoming.md").exists());
    assert!(!is_interrupted(&copies.writer.history_dir).unwrap());
}

#[test]
fn late_collision_retains_both_snapshots_and_blocks_replay_after_reopen() {
    let mut copies = Copies::new();
    copies.other.create_text("a.md", "first addition").unwrap();
    copies.other.create_text("b.md", "second addition").unwrap();
    let local = copies.local_selection();
    let (incoming, roots) = copies.stage_incoming();
    COLLISION.set(Some("b.md"));
    let apply = prepare_copy(&local, &incoming, &roots).unwrap();
    assert!(matches!(
        apply.apply(&mut copies.writer),
        Err(ApplyError::Interrupted)
    ));
    assert_eq!(tip(&copies.writer), local.roots().active);
    assert!(copies.writer.record_external_changes().is_err());
    assert!(matches!(
        prepare_copy(&local, &incoming, &roots)
            .unwrap()
            .apply(&mut copies.writer),
        Err(ApplyError::Interrupted)
    ));
    drop(copies.writer);
    drop(incoming);
    let root = copies.local.path();
    assert_eq!(fs::read(root.join("a.md")).unwrap(), b"first addition");
    assert_eq!(fs::read(root.join("b.md")).unwrap(), b"external work");
    let repo = Repository::open_bare(root.join(".situate/history.git")).unwrap();
    let tree = repo.find_commit(roots.active).unwrap().tree().unwrap();
    assert_eq!(
        repo.find_blob(tree.get_name("b.md").unwrap().id())
            .unwrap()
            .content(),
        b"second addition"
    );
    assert_eq!(
        repo.refname_to_id(ACTIVE_REF).unwrap(),
        local.roots().active
    );
    assert!(
        matches!(ContentStore::open(root), Err(ContentError::History(message)) if message == "native.content.history.syncApplyInterrupted")
    );
}
