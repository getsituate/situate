use super::*;
use cap_std::ambient_authority;
use std::fs;

fn sync_directory(dir: &Dir) -> io::Result<()> {
    directory_for_sync(dir)?.sync_all()
}

fn open_dir(dir: &Dir, name: &str) -> io::Result<Dir> {
    cap_primitives::fs::open_dir_nofollow(&dir.try_clone()?.into_std_file(), Path::new(name))
        .map(Dir::from_std_file)
}

fn open_note(dir: &Dir) -> io::Result<(Vec<u8>, same_file::Handle)> {
    use std::io::Read;
    let mut options = OpenOptions::new();
    options.read(true).follow(FollowSymlinks::No);
    let mut file = dir.open_with("note.md", &options)?.into_std();
    let identity = same_file::Handle::from_file(file.try_clone()?)?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    Ok((bytes, identity))
}

use crate::test_support::restricted_context;

#[test]
fn record_check_counts_links_on_the_open_handle() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("record");
    fs::write(&path, b"true").unwrap();
    let file = File::open(&path).unwrap();
    check_single_link_record(&file).unwrap();
    fs::hard_link(&path, temp.path().join("alias")).unwrap();
    assert_eq!(
        check_single_link_record(&file).unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );
}

#[test]
fn cap_std_mutation_paths_allow_local_roots_but_reject_unc() {
    for path in [r"C:\Situate\data", r"\\?\C:\Situate\data", r"relative\data"] {
        check_cap_std_mutation_path(Path::new(path)).unwrap();
    }
    for path in [
        r"\\localhost\share",
        r"\\?\UNC\localhost\share\app",
        r"\\?\unc\localhost\share",
    ] {
        assert_eq!(
            check_cap_std_mutation_path(Path::new(path))
                .unwrap_err()
                .kind(),
            io::ErrorKind::Unsupported
        );
    }
}

#[test]
fn detached_identity_comparison_uses_all_identifier_bytes_and_volume() {
    use windows_sys::Win32::Storage::FileSystem::{FILE_ID_128, FILE_ID_INFO};
    let original = FILE_ID_INFO {
        VolumeSerialNumber: 7,
        FileId: FILE_ID_128 {
            Identifier: [0; 16],
        },
    };
    assert!(same_windows_file_ids(&original, &original));
    for byte in 0..16 {
        let mut replacement = original;
        replacement.FileId.Identifier[byte] = 1;
        assert!(!same_windows_file_ids(&original, &replacement));
    }
    let mut other_volume = original;
    other_volume.VolumeSerialNumber = 8;
    assert!(!same_windows_file_ids(&original, &other_volume));
}

#[test]
fn restricted_token_retains_identity_across_ancestor_move_and_replacement() {
    let _context = restricted_context().unwrap();
    let temp = tempfile::tempdir().unwrap();
    fs::create_dir_all(temp.path().join("source/sub")).unwrap();
    fs::write(temp.path().join("source/sub/note.md"), b"original").unwrap();
    let root = Dir::open_ambient_dir(temp.path(), ambient_authority()).unwrap();
    let (directory, identity) = {
        let source = open_dir(&root, "source").unwrap();
        let sub = open_dir(&source, "sub").unwrap();
        let (_, identity) = open_note(&sub).unwrap();
        let directory = same_file::Handle::from_file(sub.into_std_file()).unwrap();
        (
            PatchIdentity::directory(directory).unwrap(),
            PatchIdentity::new(identity, true).unwrap(),
        )
    };
    rename_noreplace(&root, "source", &root, "moved").unwrap();
    assert!(!temp.path().join("source").exists());
    let moved = open_dir(&root, "moved").unwrap();
    let sub = open_dir(&moved, "sub").unwrap();
    let candidate = same_file::Handle::from_file(sub.try_clone().unwrap().into_std_file()).unwrap();
    assert!(directory.matches(&candidate).unwrap());
    let (bytes, candidate) = open_note(&sub).unwrap();
    assert_eq!(bytes, b"original");
    assert!(identity.matches(&candidate).unwrap());
    sub.rename("note.md", &sub, "retained.md").unwrap();
    sub.write("note.md", b"original").unwrap();
    let (bytes, replacement) = open_note(&sub).unwrap();
    assert_eq!(bytes, b"original");
    assert!(!identity.matches(&replacement).unwrap());
    assert_eq!(sub.read("retained.md").unwrap(), b"original");
}

#[test]
fn held_directory_blocks_replacement_and_syncs_the_original() {
    let temp = tempfile::tempdir().unwrap();
    let data = temp.path().join("data");
    let other = temp.path().join("other");
    fs::create_dir(&data).unwrap();
    fs::create_dir(&other).unwrap();
    let root = Dir::open_ambient_dir(temp.path(), ambient_authority()).unwrap();
    let dir = Dir::from_std_file(
        cap_primitives::fs::open_dir_nofollow(&root.into_std_file(), Path::new("data")).unwrap(),
    );
    let original = same_file::Handle::from_file(dir.try_clone().unwrap().into_std_file()).unwrap();
    assert_eq!(
        fs::rename(&data, temp.path().join("moved"))
            .unwrap_err()
            .raw_os_error(),
        Some(32)
    );
    assert!(!temp.path().join("moved").exists());
    dir.write("saved", b"contents").unwrap();

    let sync_handle = directory_for_sync(&dir).unwrap();
    assert_eq!(
        same_file::Handle::from_file(sync_handle.try_clone().unwrap()).unwrap(),
        original
    );
    sync_handle.sync_all().unwrap();
    sync_directory(&dir).unwrap();
    assert_eq!(fs::read(data.join("saved")).unwrap(), b"contents");
    assert!(fs::read_dir(other).unwrap().next().is_none());
}

fn staged_history() -> (tempfile::TempDir, Dir, PathBuf, File) {
    let temp = tempfile::tempdir().unwrap();
    let marker = Dir::open_ambient_dir(temp.path(), ambient_authority()).unwrap();
    marker.create_dir("stage").unwrap();
    marker.write("stage/HEAD", b"ref: refs/heads/main").unwrap();
    let reader = File::open(temp.path().join("stage/HEAD")).unwrap();
    let target = directory_path(&marker).unwrap().join("history.git");
    (temp, marker, target, reader)
}

#[test]
fn history_publication_continues_when_a_reader_closes() {
    let (_temp, marker, target, reader) = staged_history();
    let mut reader = Some(reader);
    publish_history_with_wait(&marker, "stage", &target, |_| {
        drop(reader.take());
        let error = marker.rename("stage", &marker, "moved").unwrap_err();
        assert_eq!(error.raw_os_error(), Some(32));
    })
    .unwrap();
    assert!(reader.is_none());
    assert_eq!(
        marker.read("history.git/HEAD").unwrap(),
        b"ref: refs/heads/main"
    );
    assert!(!marker.try_exists("stage").unwrap());
}

#[test]
fn history_publication_returns_access_denied_if_the_reader_stays_open() {
    let (_temp, marker, target, _reader) = staged_history();
    let mut waits = 0;
    let error = publish_history_with_wait(&marker, "stage", &target, |_| {
        waits += 1;
        assert!(waits <= 5);
    })
    .unwrap_err();
    assert_eq!(error.raw_os_error(), Some(5));
    assert!(marker.try_exists("stage/HEAD").unwrap());
    assert!(!marker.try_exists("history.git").unwrap());
}

#[test]
fn history_publication_does_not_replace_a_destination_created_while_waiting() {
    let (_temp, marker, target, reader) = staged_history();
    let mut reader = Some(reader);
    let result = publish_history_with_wait(&marker, "stage", &target, |_| {
        drop(reader.take());
        marker.create_dir("history.git").unwrap();
    });
    assert!(result.is_err());
    assert!(fs::read_dir(target).unwrap().next().is_none());
    assert!(marker.try_exists("stage/HEAD").unwrap());
}

#[test]
fn directory_reopen_sharing_errors_are_propagated() {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::{FILE_FLAG_BACKUP_SEMANTICS, FILE_SHARE_READ};
    let temp = tempfile::tempdir().unwrap();
    let file = fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(temp.path())
        .unwrap();
    let dir = Dir::from_std_file(file);
    assert_eq!(sync_directory(&dir).unwrap_err().raw_os_error(), Some(32));
}
