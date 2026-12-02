use super::*;
use std::{fs, path::PathBuf};

const BINDING: Uuid = Uuid::from_u128(42);
const BODY: &[u8] = &[0x84, 0x01, 0x00, 0xff, 0x80, 0x0d, 0x0a, 0];

fn key() -> MutationKey {
    MutationKey {
        action: 4,
        operation: [1; 32],
        service: [2; 32],
        account: Uuid::from_u128(0x00112233_4455_4677_8899_aabbccddee01),
        copy: Some(Uuid::from_u128(0x00112233_4455_4677_8899_aabbccddee02)),
        device: Uuid::from_u128(0x00112233_4455_4677_8899_aabbccddee03),
    }
}

fn request() -> PendingMutation {
    PendingMutation::new(BINDING, key(), BODY.to_vec()).unwrap()
}

fn journal(root: &Path) -> MutationJournal {
    MutationJournal::open(root, BINDING).unwrap()
}

fn path(root: &Path, extension: &str) -> PathBuf {
    root.join(DIRECTORY).join(format!("{BINDING}.{extension}"))
}

#[test]
fn lost_receipt_reopens_exact_original_bytes_and_only_explicit_resolution_clears() {
    let root = tempfile::tempdir().unwrap();
    let original = request();
    {
        let journal = journal(root.path());
        assert!(journal.pending().unwrap().is_none());
        journal.prepare(&original).unwrap();
    }

    let reopened = journal(root.path());
    let pending = reopened.pending().unwrap().unwrap();
    assert!(pending.key() == key());
    assert_eq!(pending.body(), BODY);
    let record_path = path(root.path(), "pending");
    let original_file = fs::read(&record_path).unwrap();
    reopened.prepare(&pending).unwrap();
    assert_eq!(fs::read(&record_path).unwrap(), original_file);
    assert!(reopened.pending().unwrap().is_some());
    reopened
        .resolve(&pending, Resolution::VerifiedAndPinnedCommit)
        .unwrap();
    drop(reopened);
    assert!(journal(root.path()).pending().unwrap().is_none());
}

#[test]
fn competitors_cannot_replace_or_resolve_with_different_bytes_or_scope() {
    let root = tempfile::tempdir().unwrap();
    let first = journal(root.path());
    let second = journal(root.path());
    first.prepare(&request()).unwrap();

    let key = key();
    let mismatches = [
        MutationKey { action: 5, ..key },
        MutationKey {
            operation: [7; 32],
            ..key
        },
        MutationKey {
            service: [7; 32],
            ..key
        },
        MutationKey {
            account: key.device,
            ..key
        },
        MutationKey {
            copy: Some(key.device),
            ..key
        },
        MutationKey {
            device: key.account,
            ..key
        },
    ];
    let requests = mismatches
        .into_iter()
        .map(|key| PendingMutation::new(BINDING, key, BODY.to_vec()).unwrap())
        .chain([PendingMutation::new(BINDING, key, [0xff].to_vec()).unwrap()]);
    for different in requests {
        assert_eq!(
            second.prepare(&different).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(
            second
                .resolve(&different, Resolution::AuthorizedTerminalRejection)
                .unwrap_err()
                .kind(),
            io::ErrorKind::AlreadyExists
        );
    }
    let different_binding = PendingMutation::new(Uuid::from_u128(43), key, BODY.to_vec()).unwrap();
    assert_eq!(
        second.prepare(&different_binding).unwrap_err().kind(),
        io::ErrorKind::InvalidInput
    );
    assert!(second.pending().unwrap().unwrap() == request());

    let next = PendingMutation::new(
        BINDING,
        MutationKey {
            operation: [9; 32],
            ..key
        },
        BODY.to_vec(),
    )
    .unwrap();
    second
        .resolve(&request(), Resolution::AuthorizedTerminalRejection)
        .unwrap();
    second.prepare(&next).unwrap();
    assert!(
        first
            .resolve(&request(), Resolution::AuthorizedTerminalRejection)
            .is_err()
    );
    assert!(first.pending().unwrap().unwrap() == next);
}

#[test]
fn independent_handles_contend_only_for_the_same_local_binding() {
    let root = tempfile::tempdir().unwrap();
    let first = journal(root.path());
    let second = journal(root.path());
    let unrelated = MutationJournal::open(root.path(), Uuid::from_u128(43)).unwrap();
    let lock = first.acquire().unwrap();
    assert!(matches!(second.pending(), Err(error) if error.kind() == io::ErrorKind::WouldBlock));
    assert_eq!(
        second.prepare(&request()).unwrap_err().kind(),
        io::ErrorKind::WouldBlock
    );
    assert!(unrelated.pending().unwrap().is_none());
    drop(lock);
    second.prepare(&request()).unwrap();
    assert!(first.pending().unwrap().unwrap() == request());
}

#[test]
fn interrupted_stage_is_neither_dispatched_nor_replaced() {
    let root = tempfile::tempdir().unwrap();
    drop(journal(root.path()));
    let stage = path(root.path(), "stage");
    fs::write(&stage, b"partial write").unwrap();
    let reopened = journal(root.path());
    assert_invalid(&reopened);
    assert_eq!(fs::read(stage).unwrap(), b"partial write");
    assert!(!path(root.path(), "pending").exists());
}

#[cfg(target_vendor = "apple")]
#[test]
fn failed_publish_barrier_requires_a_successful_barrier_before_retry() {
    let root = tempfile::tempdir().unwrap();
    let original = request();
    let first = journal(root.path());
    let recording = crate::durable_storage::testing::start();
    recording.fail_after(0);
    assert!(first.prepare(&original).is_err());
    drop(first);

    let reopened = journal(root.path());
    recording.fail_after(0);
    assert!(reopened.pending().is_err());
    let pending = reopened.pending().unwrap().unwrap();
    assert!(pending == original);
    reopened.prepare(&pending).unwrap();
}

#[test]
fn invalid_pending_records_remain_untouched() {
    let root = tempfile::tempdir().unwrap();
    let journal = journal(root.path());
    journal.prepare(&request()).unwrap();
    let path = path(root.path(), "pending");
    let good = fs::read(&path).unwrap();
    let mut unknown_version = good.clone();
    unknown_version[8] = 2;
    let (versioned_record, digest) = unknown_version.split_at_mut(good.len() - CHECKSUM_BYTES);
    let (header, body) = versioned_record.split_at(HEADER_BYTES);
    digest.copy_from_slice(&checksum(header, body).unwrap());
    let mut corrupted = good.clone();
    corrupted[HEADER_BYTES] ^= 0x01;
    for invalid in [unknown_version, corrupted, good[..good.len() - 1].to_vec()] {
        fs::write(&path, &invalid).unwrap();
        assert_invalid(&journal);
        assert_eq!(fs::read(&path).unwrap(), invalid);
    }

    let oversized = (HEADER_BYTES + MAX_REQUEST_BYTES + CHECKSUM_BYTES + 1) as u64;
    File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_len(oversized)
        .unwrap();
    assert_invalid(&journal);
    assert_eq!(fs::metadata(path).unwrap().len(), oversized);
}

#[test]
fn another_bindings_valid_record_cannot_be_used() {
    let root = tempfile::tempdir().unwrap();
    let foreign_binding = Uuid::from_u128(43);
    let foreign = MutationJournal::open(root.path(), foreign_binding).unwrap();
    foreign
        .prepare(&PendingMutation::new(foreign_binding, key(), BODY.to_vec()).unwrap())
        .unwrap();
    fs::copy(
        root.path()
            .join(DIRECTORY)
            .join(format!("{foreign_binding}.pending")),
        path(root.path(), "pending"),
    )
    .unwrap();
    assert_invalid(&journal(root.path()));
    assert!(foreign.pending().unwrap().is_some());
}

#[test]
fn only_copy_reservation_can_omit_the_copy_id() {
    let root = tempfile::tempdir().unwrap();
    let key = key();
    for invalid in [
        MutationKey { copy: None, ..key },
        MutationKey { action: 32, ..key },
        MutationKey { action: 51, ..key },
        MutationKey {
            device: Uuid::nil(),
            ..key
        },
    ] {
        assert!(PendingMutation::new(BINDING, invalid, BODY.to_vec()).is_err());
    }
    let reservation = MutationKey {
        action: 32,
        copy: None,
        ..key
    };
    let journal = journal(root.path());
    journal
        .prepare(&PendingMutation::new(BINDING, reservation, BODY.to_vec()).unwrap())
        .unwrap();
    assert!(journal.pending().unwrap().unwrap().key() == reservation);
}

fn assert_invalid(journal: &MutationJournal) {
    assert!(matches!(journal.pending(), Err(error) if error.kind() == io::ErrorKind::InvalidData));
    assert_eq!(
        journal.prepare(&request()).unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );
    assert_eq!(
        journal
            .resolve(&request(), Resolution::AuthorizedTerminalRejection)
            .unwrap_err()
            .kind(),
        io::ErrorKind::InvalidData
    );
}
