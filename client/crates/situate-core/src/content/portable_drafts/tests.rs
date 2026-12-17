use super::*;
use std::fs;

// v2026.11.22, v2026.11.27 and v2026.12.4 store this v1 envelope. The
// formatting and escape spellings differ from current writer output.
const EDIT: &[u8] = b" {\r\n\t\"draft\": {\"base\": {\"revision\":\"e65e3086f766c32ddf5066db22a49613676d895b\", \"text\":\"old text\"}, \"path\":\"notes\\/example.md\", \"text\":\"new \\u03bb\"},\r\n\"version\": 1 }\r\n";
const EDIT_NAME: &str = "8f3818122b72a6c584d99a11c1c1391241953ab8.json";
const CREATE: &[u8] =
    br#"{"version":1,"draft":{"path":"new.txt","base":null,"text":"never published"}}"#;
const CREATE_NAME: &str = "c0528fd6cc988c0a40ce0be11bc192fc8dc5346e.json";

fn fixture() -> tempfile::TempDir {
    let source = tempfile::tempdir().unwrap();
    fs::create_dir_all(source.path().join(".situate/drafts")).unwrap();
    source
}

fn draft_dir(root: &Path) -> PathBuf {
    root.join(".situate/drafts")
}

fn framed(records: &[&[u8]]) -> Vec<u8> {
    let mut bytes = b"SDR\x01".to_vec();
    bytes.extend_from_slice(&(records.len() as u32).to_be_bytes());
    for record in records {
        bytes.extend_from_slice(&(record.len() as u32).to_be_bytes());
        bytes.extend_from_slice(record);
    }
    bytes
}

#[test]
fn local_artifacts_do_not_enter_drafts_or_relax_staging_checks() {
    let source = fixture();
    let dir = draft_dir(source.path());
    fs::write(dir.join(EDIT_NAME), EDIT).unwrap();
    let bundle = capture(source.path()).unwrap();
    for name in [".DS_Store", ".draft.swp", "Thumbs.db"] {
        fs::write(dir.join(name), b"local").unwrap();
        assert_eq!(capture(source.path()).unwrap(), bundle);
        assert_eq!(fs::read(dir.join(name)).unwrap(), b"local");
    }
    let stage = Dir::open_ambient_dir(dir, ambient_authority()).unwrap();
    assert!(read_records(&stage).is_err());
}

#[test]
fn git_drafts_preserve_original_json_and_bind_each_name_to_its_path() {
    let dir = tempfile::tempdir().unwrap();
    let repo = Repository::init_bare(dir.path()).unwrap();
    let bytes = framed(&[EDIT, CREATE]);
    let id = write_git_tree(&repo, &bytes).unwrap();
    let tree = repo.find_tree(id).unwrap();
    assert_eq!(tree.len(), 2);
    let edit = tree.get_name(EDIT_NAME).unwrap().id();
    assert_eq!(repo.find_blob(edit).unwrap().content(), EDIT);
    assert_eq!(read_git_tree(&repo, id).unwrap(), bytes);
    let mut builder = repo.treebuilder(None).unwrap();
    assert_eq!(
        read_git_tree(&repo, builder.write().unwrap()).unwrap(),
        framed(&[])
    );
    builder.insert(CREATE_NAME, edit, 0o100644).unwrap();
    assert!(read_git_tree(&repo, builder.write().unwrap()).is_err());
    builder.remove(CREATE_NAME).unwrap();
    builder.insert(EDIT_NAME, edit, 0o120000).unwrap();
    assert!(read_git_tree(&repo, builder.write().unwrap()).is_err());
    assert!(write_git_tree(&repo, &framed(&[EDIT, EDIT])).is_err());
}

#[test]
fn an_imported_draft_remains_detached_even_if_its_path_is_occupied() {
    let target = fixture();
    let root = target.path().canonicalize().unwrap();
    fs::create_dir(root.join("notes")).unwrap();
    fs::write(root.join("notes/example.md"), b"a different file").unwrap();
    let stage = tempfile::tempdir().unwrap();
    let before = capture(&root).unwrap();
    let wire = framed(&[EDIT]);
    let received = stage_recovery(&wire, stage.path()).unwrap();

    let local = draft_dir(&root).join(CREATE_NAME);
    fs::write(&local, CREATE).unwrap();
    assert!(matches!(
        received.plan_change(&before).unwrap().unwrap().install(&root),
        Err(ContentError::Io(error)) if error.kind() == io::ErrorKind::WouldBlock
    ));
    assert_eq!(fs::read(&local).unwrap(), CREATE);
    fs::remove_file(local).unwrap();

    received
        .plan_change(&before)
        .unwrap()
        .unwrap()
        .install(&root)
        .unwrap();
    confirm_draft_recovery(&root).unwrap();
    assert!(read_recovery_drafts(&root).unwrap().is_empty());
    assert_eq!(
        fs::read(root.join("notes/example.md")).unwrap(),
        b"a different file"
    );
    assert_eq!(
        fs::read(root.join(".situate").join(DETACHED).join(EDIT_NAME)).unwrap(),
        EDIT
    );
    assert_eq!(capture(&root).unwrap(), wire);

    let updated = String::from_utf8_lossy(EDIT).replace("new ", "updated ");
    let later = framed(&[updated.as_bytes()]);
    let replacement = stage_recovery(&later, stage.path()).unwrap();
    let unrelated = updated.replace(
        r#"{"revision":"e65e3086f766c32ddf5066db22a49613676d895b", "text":"old text"}"#,
        "null",
    );
    let unrelated = stage_recovery(&framed(&[unrelated.as_bytes()]), stage.path()).unwrap();
    assert!(unrelated.plan_change(&wire).unwrap().is_none());

    let local = draft_dir(&root).join(EDIT_NAME);
    fs::write(&local, EDIT).unwrap();
    assert!(
        replacement
            .plan_change(&wire)
            .unwrap()
            .unwrap()
            .install(&root)
            .is_err()
    );
    assert_eq!(fs::read(&local).unwrap(), EDIT);
    fs::remove_file(local).unwrap();

    replacement
        .plan_change(&wire)
        .unwrap()
        .unwrap()
        .install(&root)
        .unwrap();
    assert_eq!(capture(&root).unwrap(), later);
    assert!(read_recovery_drafts(&root).unwrap().is_empty());
    assert_eq!(
        fs::read(root.join("notes/example.md")).unwrap(),
        b"a different file"
    );
}

#[test]
fn saves_a_reviewed_received_draft_only_as_a_new_file() {
    let workspace = fixture();
    let root = workspace.path().canonicalize().unwrap();
    let mut store = ContentStore::open(&root).unwrap();
    store.create_folder("notes").unwrap();
    store
        .create_text("notes/example.md", "reused file")
        .unwrap();
    let detached = root.join(".situate").join(DETACHED);
    fs::create_dir(&detached).unwrap();
    fs::write(detached.join(EDIT_NAME), EDIT).unwrap();
    let received = store.received_drafts().unwrap().remove(0);
    assert_eq!(received.path, "notes/example.md");
    assert_eq!(received.text, "new λ");

    assert!(
        store
            .save_received_draft_copy(&received.path, "outdated", "Recovered.md")
            .is_err()
    );
    assert!(
        store
            .save_received_draft_copy(&received.path, &received.revision, "notes/example.md")
            .is_err()
    );
    assert!(!root.join("Recovered.md").exists());
    store
        .save_received_draft_copy(&received.path, &received.revision, "Recovered.md")
        .unwrap();
    assert_eq!(store.read_text("Recovered.md").unwrap().text, received.text);
    assert_eq!(
        store.read_text("notes/example.md").unwrap().text,
        "reused file"
    );
    assert_eq!(fs::read(detached.join(EDIT_NAME)).unwrap(), EDIT);
}

#[test]
fn draft_decoder_checks_frame_limits_without_rewriting_json() {
    let bundle = framed(&[EDIT, CREATE]);
    let limits = || BundleLimits {
        count: 2,
        record_bytes: EDIT.len(),
        bundle_bytes: bundle.len(),
    };
    let records = decode_bundle(&bundle, limits()).unwrap();
    assert_eq!(records[EDIT_NAME], EDIT);
    assert_eq!(records[CREATE_NAME], CREATE);
    for smaller in [
        BundleLimits {
            count: 1,
            ..limits()
        },
        BundleLimits {
            record_bytes: EDIT.len() - 1,
            ..limits()
        },
        BundleLimits {
            bundle_bytes: bundle.len() - 1,
            ..limits()
        },
    ] {
        assert!(decode_bundle(&bundle, smaller).is_err());
    }
}

#[test]
fn published_v1_shape_reopens_byte_for_byte_in_a_recovery_only_tree() {
    let source = fixture();
    let drafts = draft_dir(source.path());
    fs::write(drafts.join(CREATE_NAME), CREATE).unwrap();
    fs::write(drafts.join(EDIT_NAME), EDIT).unwrap();
    fs::write(source.path().join(".situate/layout.json"), "device-local").unwrap();
    fs::write(source.path().join(".situate/content.lock"), "local lock").unwrap();
    fs::create_dir(source.path().join(".situate/history.git")).unwrap();
    let expected = vec![
        Draft {
            path: "new.txt".into(),
            base: None,
            text: "never published".into(),
        },
        Draft {
            path: "notes/example.md".into(),
            base: Some(TextVersion {
                text: "old text".into(),
                revision: "e65e3086f766c32ddf5066db22a49613676d895b".into(),
            }),
            text: "new λ".into(),
        },
    ];
    let bundle = capture(source.path()).unwrap();
    assert_eq!(bundle, framed(&[EDIT, CREATE]));
    let parent = tempfile::tempdir().unwrap();
    for _ in 0..2 {
        let staged = stage_recovery(&bundle, parent.path()).unwrap();
        assert!(!staged.is_empty());
        let root = staged.recovery_root();
        assert_eq!(staged.read().unwrap(), expected);
        assert_eq!(fs::read(root.join(EDIT_NAME)).unwrap(), EDIT);
        assert_eq!(fs::read(root.join(CREATE_NAME)).unwrap(), CREATE);
        assert_eq!(fs::read_dir(root).unwrap().count(), 2);
        assert!(crate::workspaces::inspect(root).is_err());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(root).unwrap().permissions().mode() & 0o777,
                0o700
            );
        }
        let path = root.to_path_buf();
        drop(staged);
        assert!(!path.exists());
    }
    assert_eq!(fs::read(drafts.join(EDIT_NAME)).unwrap(), EDIT);
    assert_eq!(fs::read(drafts.join(CREATE_NAME)).unwrap(), CREATE);
    assert_eq!(
        fs::read(source.path().join(".situate/layout.json")).unwrap(),
        b"device-local"
    );
    assert_eq!(
        fs::read(source.path().join(".situate/content.lock")).unwrap(),
        b"local lock"
    );
}

#[test]
fn interrupted_writer_draft_stays_detached_from_an_identical_replacement() {
    let source = fixture();
    let reused = source.path().join("same.md");
    fs::write(&reused, "old text").unwrap();
    let mut store = ContentStore::open(source.path()).unwrap();
    let base = store.read_text("same.md").unwrap();
    text_writes::INTERRUPT.set(2);
    assert!(matches!(
        store.save("same.md", &base, "interrupted edit").unwrap(),
        SaveOutcome::SavedHistoryFailed { .. }
    ));
    assert_eq!(fs::read(&reused).unwrap(), b"interrupted edit");
    fs::rename(&reused, source.path().join("original.md")).unwrap();
    fs::write(&reused, "old text").unwrap();
    let before = store.repo.head().unwrap().target();
    assert!(store.history_dir.try_exists(text_writes::INTENT).unwrap());
    drop(store);
    let draft = draft_dir(source.path()).join("70268606407904de2a2426c453a259264d96cb54.json");
    let bytes = fs::read(&draft).unwrap();
    let bundle = capture(source.path()).unwrap();
    let parent = tempfile::tempdir().unwrap();
    let staged = stage_recovery(&bundle, parent.path()).unwrap();
    let root = staged.recovery_root();
    assert_eq!(
        staged.read().unwrap(),
        vec![Draft {
            path: "same.md".into(),
            base: Some(base),
            text: "interrupted edit".into()
        }]
    );
    assert!(!root.join("same.md").exists());
    assert!(!root.join(".situate/history.git").exists());
    assert_eq!(fs::read(&reused).unwrap(), b"old text");
    assert_eq!(
        fs::read(source.path().join("original.md")).unwrap(),
        b"interrupted edit"
    );
    assert_eq!(fs::read(draft).unwrap(), bytes);
    let repo = Repository::open_bare(source.path().join(".situate/history.git")).unwrap();
    assert_eq!(repo.head().unwrap().target(), before);
}

#[test]
fn unclassified_or_corrupt_records_block_capture_and_restore() {
    let source = fixture();
    let path = draft_dir(source.path()).join(EDIT_NAME);
    let parent = tempfile::tempdir().unwrap();
    for record in [
        br#"{"version":2,"draft":{"path":"notes/example.md","text":"text"}}"#.as_slice(),
        br#"{"version":1,"draft":{"path":"notes/example.md","text":"text"},"extra":1}"#,
        br#"{"version":1,"draft":{"path":"notes/example.md","base":null,"text":"text","anchorRevision":"unknown"}}"#,
        br#"{"version":1,"draft":{"path":"notes/example.md","base":{"text":"old text","revision":"e65e3086f766c32ddf5066db22a49613676d895b","extra":1},"text":"text"}}"#,
        br#"{"version":1,"draft":{"path":"notes/example.md","base":{"text":"old text","revision":"wrong"},"text":"text"}}"#,
        br#"{"version":1,"draft":{"path":"../escape","base":null,"text":"text"}}"#,
        br#"{"version":1,"draft":{"path":"notes/example.md","text":"text","text":"second"}}"#,
        b"truncated draft",
    ] {
        fs::write(&path, record).unwrap();
        assert!(capture(source.path()).is_err());
        assert!(stage_recovery(&framed(&[EDIT, record]), parent.path()).is_err());
        assert_eq!(fs::read(&path).unwrap(), record);
        assert_eq!(fs::read_dir(parent.path()).unwrap().count(), 0);
    }
    fs::write(&path, CREATE).unwrap();
    assert!(capture(source.path()).is_err());
    fs::remove_file(&path).unwrap();
    let extra = draft_dir(source.path()).join(".situate-write-interrupted");
    fs::write(&extra, EDIT).unwrap();
    assert!(capture(source.path()).is_err());
    assert_eq!(fs::read(extra).unwrap(), EDIT);
}

#[test]
fn malformed_bundle_leaves_no_stage() {
    let parent = tempfile::tempdir().unwrap();
    let bundle = framed(&[EDIT, CREATE]);
    let mut trailing = bundle.clone();
    trailing.push(0);
    for invalid in [
        b"SDR\x02\0\0\0\0".as_slice(),
        b"SDR\x01\0\0\x04\x01",
        &bundle[..bundle.len() - 1],
        &bundle[..HEADER_BYTES + FRAME_BYTES + EDIT.len()],
        &trailing,
        &framed(&[EDIT, EDIT]),
        &framed(&[CREATE, EDIT]),
    ] {
        assert!(stage_recovery(invalid, parent.path()).is_err());
    }
    assert_eq!(fs::read_dir(parent.path()).unwrap().count(), 0);
}

#[test]
fn refuses_more_than_1024_valid_records() {
    let source = fixture();
    let drafts = draft_dir(source.path());
    let mut records = BTreeMap::new();
    for number in 0..=1024 {
        let path = format!("note-{number}.md");
        let bytes =
            format!(r#"{{"version":1,"draft":{{"path":"{path}","base":null,"text":"retained"}}}}"#);
        let name = draft_name(&path).unwrap();
        fs::write(drafts.join(&name), bytes.as_bytes()).unwrap();
        records.insert(name, bytes);
    }
    let slices = records
        .values()
        .map(|record| record.as_bytes())
        .collect::<Vec<_>>();
    let parent = tempfile::tempdir().unwrap();
    assert!(stage_recovery(&framed(&slices), parent.path()).is_err());
    assert!(capture(source.path()).is_err());
    assert_eq!(fs::read_dir(parent.path()).unwrap().count(), 0);
    fs::remove_file(drafts.join(records.last_key_value().unwrap().0)).unwrap();
    assert_eq!(capture(source.path()).unwrap(), framed(&slices[..1024]));
}

#[test]
fn enforces_record_and_bundle_byte_limits_on_valid_json() {
    let source = fixture();
    let drafts = draft_dir(source.path());
    let parent = tempfile::tempdir().unwrap();
    let mut edit = EDIT.to_vec();
    edit.resize(MAX_RECORD_BYTES, b' ');
    let mut create = CREATE.to_vec();
    create.resize(
        MAX_BUNDLE_BYTES - HEADER_BYTES - 2 * FRAME_BYTES - edit.len(),
        b' ',
    );
    fs::write(drafts.join(EDIT_NAME), &edit).unwrap();
    fs::write(drafts.join(CREATE_NAME), &create).unwrap();
    let bundle = capture(source.path()).unwrap();
    assert_eq!(bundle.len(), MAX_BUNDLE_BYTES);
    let staged = stage_recovery(&bundle, parent.path()).unwrap();
    assert!(!staged.is_empty());
    drop((bundle, staged));

    create.push(b' ');
    fs::write(drafts.join(CREATE_NAME), &create).unwrap();
    assert!(capture(source.path()).is_err());
    assert!(stage_recovery(&framed(&[&edit, &create]), parent.path()).is_err());
    fs::remove_file(drafts.join(CREATE_NAME)).unwrap();

    edit.push(b' ');
    fs::write(drafts.join(EDIT_NAME), &edit).unwrap();
    assert!(capture(source.path()).is_err());
    assert!(stage_recovery(&framed(&[&edit]), parent.path()).is_err());
    assert_eq!(fs::read(drafts.join(EDIT_NAME)).unwrap(), edit);
    assert_eq!(fs::read_dir(parent.path()).unwrap().count(), 0);
}

#[test]
fn missing_draft_directory_does_not_initialize_the_source_or_stage_inside_it() {
    let source = fixture();
    fs::remove_dir(draft_dir(source.path())).unwrap();
    let bundle = capture(source.path()).unwrap();
    assert!(!draft_dir(source.path()).exists());
    assert!(stage_recovery(&bundle, source.path()).is_err());
    let parent = tempfile::tempdir().unwrap();
    let staged = stage_recovery(&bundle, parent.path()).unwrap();
    assert!(staged.is_empty());
    assert!(staged.read().unwrap().is_empty());
}

#[cfg(unix)]
#[test]
fn refuses_linked_draft_directories_and_records() {
    use situate_host::unix_test_support::symlink;
    let source = fixture();
    let drafts = draft_dir(source.path());
    let other = tempfile::tempdir().unwrap();
    let outside = other.path().join(EDIT_NAME);
    fs::write(&outside, EDIT).unwrap();
    let record = drafts.join(EDIT_NAME);
    symlink(&outside, &record).unwrap();
    assert!(capture(source.path()).is_err());
    fs::remove_file(&record).unwrap();
    fs::hard_link(&outside, &record).unwrap();
    assert!(capture(source.path()).is_err());
    fs::remove_file(&record).unwrap();
    fs::remove_dir(&drafts).unwrap();
    symlink(other.path(), &drafts).unwrap();
    assert!(capture(source.path()).is_err());
    fs::remove_file(&drafts).unwrap();
    symlink(other.path().join("absent"), &drafts).unwrap();
    assert!(capture(source.path()).is_err());
    assert_eq!(fs::read(outside).unwrap(), EDIT);
}
