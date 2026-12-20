use super::*;
use cap_std::ambient_authority;
use std::{io::Cursor, process::Command};

fn managed(root: &Path) -> Dir {
    Dir::open_ambient_dir(root.join(".situate"), ambient_authority()).unwrap()
}

#[test]
fn pending_legacy_manifest_can_sort_siblings_before_descendants() {
    let root = tempfile::tempdir().unwrap();
    let marker = root.path().join(".situate");
    std::fs::create_dir(&marker).unwrap();
    let managed = managed(root.path());
    let control = fs::ensure_child(&managed, fs::CONTROL).unwrap();
    let mut archive = tar::Builder::new(control.create(RECOVERABLE).unwrap());
    let mut old = BTreeMap::new();
    for (name, data) in [("a", ""), ("a/b", "nested"), ("a.txt", "sibling")] {
        let directory = name == "a";
        let mode = if directory { 0o700 } else { 0o600 };
        let bytes = data.len() as u64;
        archive
            .append_data(
                &mut header(directory, mode, bytes),
                format!("payload/{name}"),
                data.as_bytes(),
            )
            .unwrap();
        let digest = if directory {
            String::new()
        } else {
            format!("{:x}", Sha256::digest(data))
        };
        old.insert(
            name.replace('/', std::path::MAIN_SEPARATOR_STR),
            Entry {
                directory,
                mode,
                bytes,
                digest,
            },
        );
    }
    let bytes = serde_json::to_vec(&old).unwrap();
    archive
        .append_data(
            &mut header(false, 0o600, bytes.len() as u64),
            "manifest.json",
            bytes.as_slice(),
        )
        .unwrap();
    archive.finish().unwrap();
    drop(archive);
    restore(&managed, &control).unwrap();
    assert_eq!(managed.read("a/b").unwrap(), b"nested");
    assert_eq!(managed.read("a.txt").unwrap(), b"sibling");
}

#[test]
fn invalid_payload_order_cannot_hide_duplicates_or_missing_directories() {
    let file = Entry {
        directory: false,
        mode: 0o600,
        bytes: 0,
        digest: String::new(),
    };
    for (first, next) in [("a", "a"), ("a", "a/b"), ("a", "b/c"), ("z", "a")] {
        let mut manifest = Manifest::new(Sha256::new()).unwrap();
        manifest.record(first, &file).unwrap();
        assert!(
            manifest
                .record(&next.replace('/', std::path::MAIN_SEPARATOR_STR), &file)
                .is_err()
        );
    }
}

#[test]
fn oversized_tar_extension_is_rejected_before_reading_its_body() {
    let mut description = header(false, 0o600, LEGACY_MANIFEST_LIMIT + 1);
    description.set_entry_type(tar::EntryType::GNULongName);
    description.set_cksum();
    let mut archive = tar::Archive::new(Cursor::new(description.as_bytes()));
    let mut entries = archive_entries(&mut archive).unwrap();
    assert!(
        matches!(entries.next(), Some(Err(error)) if error.kind() == MigrationErrorKind::RestorationFailed)
    );
}

#[test]
#[ignore = "Creates 98,304 loose-object files and verifies their recovery archive"]
fn large_loose_history_survives_interrupted_publication_and_rejects_late_corruption() {
    const CHILD: &str = "SITUATE_TEST_LARGE_BACKUP";
    if let Some(root) = std::env::var_os(CHILD) {
        let managed = managed(Path::new(&root));
        let control = fs::ensure_child(&managed, fs::CONTROL).unwrap();
        create(&managed, &control).unwrap();
        panic!("Missed publication checkpoint");
    }
    let root = tempfile::tempdir().unwrap();
    let marker = root.path().join(".situate");
    let objects = marker.join("history.git/objects");
    for bucket in 0..256 {
        let group = objects.join(format!("{bucket:02x}"));
        std::fs::create_dir_all(&group).unwrap();
        for item in 0..384 {
            std::fs::write(group.join(format!("{item:038x}")), b"owner").unwrap();
        }
    }
    let status = Command::new(std::env::current_exe().unwrap())
        .args([
            "--ignored",
            "large_loose_history_survives_interrupted_publication",
        ])
        .env(CHILD, root.path())
        .env("SITUATE_MIGRATION_TEST_CRASH", "backup-published")
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(73));
    let managed = managed(root.path());
    let control = fs::child(&managed, fs::CONTROL).unwrap();
    let verified = verify(&control).unwrap();
    let (position, size) = tar::Archive::new(verified.file)
        .entries_with_seek()
        .unwrap()
        .map(|entry| entry.unwrap())
        .find(|entry| entry.path().unwrap() == Path::new("manifest.json"))
        .map(|entry| (entry.raw_file_position(), entry.size()))
        .unwrap();
    assert!(size > 16 * 1024 * 1024);
    let mut file = control
        .open_with(RECOVERABLE, fs::options().write(true))
        .unwrap();
    file.seek(SeekFrom::Start(position + size - 4)).unwrap();
    file.write_all(b"!").unwrap();
    drop(file);
    managed.write("live", "untouched").unwrap();
    assert!(restore(&managed, &control).is_err());
    assert_eq!(managed.read("live").unwrap(), b"untouched");
}
