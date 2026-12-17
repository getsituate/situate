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

fn reservation_request() -> PendingMutation {
    PendingMutation::new(
        BINDING,
        MutationKey {
            action: 32,
            copy: None,
            ..key()
        },
        BODY.to_vec(),
    )
    .unwrap()
}

#[test]
fn management_acknowledgement_clears_only_the_exact_management_record() {
    let root = tempfile::tempdir().unwrap();
    let publication = request();
    journal(root.path()).prepare(&publication).unwrap();
    assert_eq!(
        journal(root.path())
            .resolve(&publication, Resolution::ConfirmedManagementReceipt)
            .unwrap_err()
            .kind(),
        io::ErrorKind::InvalidInput,
    );
    journal(root.path())
        .resolve(&publication, Resolution::VerifiedAndPinnedCommit)
        .unwrap();

    let key = MutationKey {
        action: 35,
        ..key()
    };
    let deletion = PendingMutation::new(BINDING, key, BODY.to_vec()).unwrap();
    let conflicting = PendingMutation::new(BINDING, key, vec![1]).unwrap();
    journal(root.path()).prepare(&deletion).unwrap();
    assert_eq!(
        journal(root.path())
            .resolve(&conflicting, Resolution::ConfirmedManagementReceipt)
            .unwrap_err()
            .kind(),
        io::ErrorKind::AlreadyExists,
    );
    assert!(journal(root.path()).pending().unwrap() == Some(deletion));
    let reopened = journal(root.path()).pending().unwrap().unwrap();
    journal(root.path())
        .resolve(&reopened, Resolution::ConfirmedManagementReceipt)
        .unwrap();
    assert!(journal(root.path()).pending().unwrap().is_none());
}

#[test]
fn incomplete_publication_spool_cannot_replace_or_reopen_an_intent() {
    let root = tempfile::tempdir().unwrap();
    let journal = journal(root.path());
    let original = request();
    assert!(
        journal
            .prepare_publication(&original, |file| {
                file.write_all(b"partial")?;
                Err(io::Error::other("injected write failure"))
            })
            .is_err()
    );
    let spool = path(root.path(), "publication");
    assert!(spool.exists());
    assert!(journal.pending().unwrap().is_none());
    assert!(!spool.exists());
    journal
        .prepare_publication(&original, |file| file.write_all(b"sealed units"))
        .unwrap();
    assert_eq!(
        journal
            .prepare_publication(&original, |_| panic!("pending spool must not be rewritten"))
            .unwrap_err()
            .kind(),
        io::ErrorKind::AlreadyExists
    );
    assert!(journal.pending().unwrap().unwrap() == original);
    let mut bytes = Vec::new();
    journal
        .open_publication_spool(&original)
        .unwrap()
        .read_to_end(&mut bytes)
        .unwrap();
    assert_eq!(bytes, b"sealed units");
    journal
        .resolve_publication(&original, Resolution::VerifiedAndPinnedCommit)
        .unwrap();
    assert!(journal.pending().unwrap().is_none());
    assert!(!path(root.path(), "publication").exists());
}

#[cfg(target_vendor = "apple")]
#[test]
fn publication_spool_survives_uncertain_intent_and_removal_barriers() {
    use crate::durable_storage::testing;

    let root = tempfile::tempdir().unwrap();
    let original = request();
    let journal = journal(root.path());
    let recording = testing::start();
    recording.fail_after(0);
    assert!(
        journal
            .prepare_publication(&original, |file| file.write_all(b"sealed units"))
            .is_err()
    );
    assert!(journal.pending().unwrap().is_none());
    // Spool and packet barriers succeeded; the published intent directory barrier did not.
    recording.fail_after(2);
    assert!(
        journal
            .prepare_publication(&original, |file| file.write_all(b"sealed units"))
            .is_err()
    );
    assert!(journal.pending().unwrap().unwrap() == original);
    let mut bytes = Vec::new();
    journal
        .open_publication_spool(&original)
        .unwrap()
        .read_to_end(&mut bytes)
        .unwrap();
    assert_eq!(bytes, b"sealed units");

    recording.fail_after(0);
    assert!(
        journal
            .resolve_publication(&original, Resolution::VerifiedAndPinnedCommit)
            .is_err()
    );
    assert_eq!(
        fs::read(path(root.path(), "publication")).unwrap(),
        b"sealed units"
    );
    journal
        .resolve_publication(&original, Resolution::VerifiedAndPinnedCommit)
        .unwrap();
    assert!(journal.pending().unwrap().is_none());
    assert!(!path(root.path(), "publication").exists());
}

#[test]
fn sealed_recovery_is_separate_from_the_exact_packet_and_cannot_be_replaced() {
    let root = tempfile::tempdir().unwrap();
    let key = MutationKey { action: 2, ..key() };
    let request = || PendingMutation::new(BINDING, key, BODY.to_vec()).unwrap();
    let sealed = vec![0x82, 0x58, 0x04, 0xe9, 0xa2, 0x03, 0xaa];
    let original = request().with_sealed_recovery(sealed.clone()).unwrap();
    journal(root.path()).prepare(&original).unwrap();
    let reopened = journal(root.path());
    let pending = reopened.pending().unwrap().unwrap();
    assert_eq!(pending.body(), BODY);
    assert_eq!(pending.sealed_recovery(), Some(sealed.as_slice()));
    assert_eq!(
        reopened.prepare(&request()).unwrap_err().kind(),
        io::ErrorKind::AlreadyExists
    );

    let file = path(root.path(), "pending");
    let mut bytes = fs::read(&file).unwrap();
    let payload_len = bytes.len() - CHECKSUM_BYTES;
    let (payload, trailer) = bytes.split_at_mut(payload_len);
    payload[HEADER_BYTES..HEADER_BYTES + 2].copy_from_slice(&0u16.to_be_bytes());
    trailer.copy_from_slice(&checksum(&payload[..HEADER_BYTES], &payload[HEADER_BYTES..]).unwrap());
    fs::write(&file, &bytes).unwrap();
    assert_eq!(
        reopened.pending().err().unwrap().kind(),
        io::ErrorKind::InvalidData
    );
    assert_eq!(fs::read(file).unwrap(), bytes);
}

#[test]
fn reservation_receipt_has_fixed_framing_and_does_not_replace_later_mutations() {
    const RECEIPT: &[u8] = &[0x81, 0x01];
    let root = tempfile::tempdir().unwrap();
    let first = journal(root.path());
    let original = reservation_request();
    assert_eq!(
        first
            .record_reservation_receipt(&original, RECEIPT)
            .unwrap_err()
            .kind(),
        io::ErrorKind::NotFound
    );
    first.prepare(&original).unwrap();
    for resolution in [
        Resolution::VerifiedAndPinnedCommit,
        Resolution::AuthorizedTerminalRejection,
    ] {
        assert_eq!(
            first.resolve(&original, resolution).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
        assert!(first.pending().unwrap().unwrap() == original);
    }
    assert_eq!(
        first
            .record_reservation_receipt(&original, &[0; 129])
            .unwrap_err()
            .kind(),
        io::ErrorKind::InvalidInput
    );
    first
        .record_reservation_receipt(&original, RECEIPT)
        .unwrap();
    drop(first);
    let reopened = journal(root.path());
    let ReservationJournalState::Resolved { key, body } = reopened.reservation_state().unwrap()
    else {
        panic!("receipt missing after reopen");
    };
    assert!(key == original.key());
    assert_eq!(body, RECEIPT);
    reopened
        .resolve(&original, Resolution::VerifiedAndPinnedCommit)
        .unwrap();
    let another = PendingMutation::new(
        BINDING,
        MutationKey {
            operation: [7; 32],
            ..original.key()
        },
        BODY.to_vec(),
    )
    .unwrap();
    assert_eq!(
        reopened
            .resolve(&another, Resolution::VerifiedAndPinnedCommit)
            .unwrap_err()
            .kind(),
        io::ErrorKind::AlreadyExists
    );
    assert!(reopened.pending().unwrap().is_none());
    assert_eq!(
        reopened.prepare(&original).unwrap_err().kind(),
        io::ErrorKind::AlreadyExists
    );

    let disk_path = path(root.path(), "reservation");
    let disk = fs::read(&disk_path).unwrap();
    let expected = concat!(
        "53495453594e520001200000000000000000000000000000002a010101010101",
        "0101010101010101010101010101010101010101010101010101020202020202",
        "0202020202020202020202020202020202020202020202020202001122334455",
        "46778899aabbccddee0100000000000000000000000000000000001122334455",
        "46778899aabbccddee038101",
        "921e29315559d6808a121af9254e534fc639d4df",
    );
    let expected: Vec<u8> = expected
        .as_bytes()
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
        .collect();
    assert_eq!(disk, expected);

    reopened.prepare(&request()).unwrap();
    reopened
        .record_reservation_receipt(&original, RECEIPT)
        .unwrap();
    assert!(reopened.pending().unwrap().unwrap() == request());
    assert_eq!(
        reopened
            .record_reservation_receipt(&original, &[0x80])
            .unwrap_err()
            .kind(),
        io::ErrorKind::AlreadyExists
    );

    let mut invalid = disk;
    *invalid.last_mut().unwrap() ^= 1;
    fs::write(&disk_path, &invalid).unwrap();
    assert!(
        matches!(reopened.reservation_state(), Err(error) if error.kind() == io::ErrorKind::InvalidData)
    );
    assert_eq!(fs::read(disk_path).unwrap(), invalid);
}

#[cfg(target_vendor = "apple")]
#[test]
fn reservation_receipt_barrier_must_succeed_before_pending_is_removed() {
    let root = tempfile::tempdir().unwrap();
    let original = reservation_request();
    let first = journal(root.path());
    first.prepare(&original).unwrap();
    let recording = crate::durable_storage::testing::start();
    recording.fail_after(1);
    assert!(
        first
            .record_reservation_receipt(&original, b"receipt")
            .is_err()
    );
    assert!(path(root.path(), "pending").is_file());
    assert!(path(root.path(), "reservation").is_file());
    drop(first);

    let second = journal(root.path());
    assert!(second.pending().unwrap().unwrap() == original);
    recording.fail_after(0);
    assert!(
        second
            .resolve(&original, Resolution::VerifiedAndPinnedCommit)
            .is_err()
    );
    assert!(path(root.path(), "pending").is_file());
    assert!(
        matches!(second.reservation_state().unwrap(), ReservationJournalState::Resolved { body, .. } if body == b"receipt")
    );
    recording.fail_after(1);
    assert!(
        second
            .record_reservation_receipt(&original, b"receipt")
            .is_err()
    );
    assert!(!path(root.path(), "pending").exists());
    assert!(path(root.path(), "reservation").is_file());
    second
        .record_reservation_receipt(&original, b"receipt")
        .unwrap();
    assert!(second.pending().unwrap().is_none());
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
    write_stage(&first, b"write in progress");
    assert!(matches!(second.pending(), Err(error) if error.kind() == io::ErrorKind::WouldBlock));
    assert_eq!(
        second.prepare(&request()).unwrap_err().kind(),
        io::ErrorKind::WouldBlock
    );
    assert!(unrelated.pending().unwrap().is_none());
    assert_eq!(
        fs::read(path(root.path(), "stage")).unwrap(),
        b"write in progress"
    );
    drop(lock);
    second.prepare(&request()).unwrap();
    assert!(first.pending().unwrap().unwrap() == request());
}

fn write_stage(journal: &MutationJournal, bytes: &[u8]) {
    let mut options = private_options();
    options.write(true).create_new(true);
    journal
        .dir
        .open_with(&journal.stage, &options)
        .unwrap()
        .write_all(bytes)
        .unwrap();
}

#[test]
fn interrupted_stage_is_discarded_without_dispatching_or_erasing_pending_bytes() {
    let root = tempfile::tempdir().unwrap();
    let first = journal(root.path());
    write_stage(&first, b"partial write");
    drop(first);
    let reopened = journal(root.path());
    assert!(reopened.pending().unwrap().is_none());
    assert!(!path(root.path(), "stage").exists());

    reopened.prepare(&request()).unwrap();
    let pending_path = path(root.path(), "pending");
    let original = fs::read(&pending_path).unwrap();
    write_stage(&reopened, &original);
    drop(reopened);
    let reopened = journal(root.path());
    assert!(reopened.pending().unwrap().unwrap() == request());
    assert!(!path(root.path(), "stage").exists());
    assert_eq!(fs::read(pending_path).unwrap(), original);

    reopened
        .resolve(&request(), Resolution::VerifiedAndPinnedCommit)
        .unwrap();
    write_stage(&reopened, &original);
    assert!(reopened.pending().unwrap().is_none());
    assert!(!path(root.path(), "stage").exists());
}

#[test]
fn malformed_stage_ownership_blocks_recovery_without_unlinking_the_entry() {
    let root = tempfile::tempdir().unwrap();
    let journal = journal(root.path());
    let stage = path(root.path(), "stage");
    fs::create_dir(&stage).unwrap();
    assert_invalid(&journal);
    assert!(stage.is_dir());
    fs::remove_dir(&stage).unwrap();

    journal.prepare(&request()).unwrap();
    let pending = path(root.path(), "pending");
    let original = fs::read(&pending).unwrap();
    fs::hard_link(&pending, &stage).unwrap();
    assert_invalid(&journal);
    assert_eq!(fs::read(stage).unwrap(), original);
    assert_eq!(fs::read(pending).unwrap(), original);
}

#[cfg(unix)]
#[test]
fn stage_symlink_is_not_recovered() {
    let root = tempfile::tempdir().unwrap();
    let journal = journal(root.path());
    let stage = path(root.path(), "stage");
    let target = root.path().join("missing");
    std::os::unix::fs::symlink(&target, &stage).unwrap();
    assert_invalid(&journal);
    assert_eq!(fs::read_link(stage).unwrap(), target);
}

#[cfg(target_vendor = "apple")]
#[test]
fn failed_stage_barrier_leaves_no_stage_or_pending_request() {
    let root = tempfile::tempdir().unwrap();
    let first = journal(root.path());
    let recording = crate::durable_storage::testing::start();
    recording.fail_after(0);
    assert!(first.prepare(&request()).is_err());
    assert!(!path(root.path(), "stage").exists());
    assert!(!path(root.path(), "pending").exists());
    journal(root.path()).prepare(&request()).unwrap();
}

#[cfg(target_vendor = "apple")]
#[test]
fn failed_publish_barrier_requires_a_successful_barrier_before_retry() {
    let root = tempfile::tempdir().unwrap();
    let original = request();
    let first = journal(root.path());
    let recording = crate::durable_storage::testing::start();
    recording.fail_after(1);
    assert!(first.prepare(&original).is_err());
    drop(first);

    let reopened = journal(root.path());
    recording.fail_after(0);
    assert!(reopened.pending().is_err());
    let pending = reopened.pending().unwrap().unwrap();
    assert!(pending == original);
    reopened.prepare(&pending).unwrap();
}

#[cfg(target_vendor = "apple")]
#[test]
fn failed_removal_barrier_is_retried_before_reporting_durable_absence() {
    let root = tempfile::tempdir().unwrap();
    let original = request();
    let first = journal(root.path());
    first.prepare(&original).unwrap();
    let recording = crate::durable_storage::testing::start();
    recording.fail_after(0);
    let resolution = Resolution::VerifiedAndPinnedCommit;
    assert!(first.resolve(&original, resolution).is_err());
    assert!(!path(root.path(), "pending").exists());
    drop(first);

    let reopened = journal(root.path());
    recording.fail_after(0);
    assert!(reopened.pending().is_err());
    recording.fail_after(0);
    assert!(reopened.resolve(&original, resolution).is_err());
    reopened.resolve(&original, resolution).unwrap();
    assert!(reopened.pending().unwrap().is_none());
    let next = PendingMutation::new(
        BINDING,
        MutationKey {
            operation: [3; 32],
            ..key()
        },
        BODY.to_vec(),
    )
    .unwrap();
    reopened.prepare(&next).unwrap();
    assert_eq!(
        reopened.resolve(&original, resolution).unwrap_err().kind(),
        io::ErrorKind::AlreadyExists
    );
    assert!(reopened.pending().unwrap().unwrap() == next);
}

#[test]
fn hard_linked_pending_record_is_neither_replayed_nor_removed() {
    let root = tempfile::tempdir().unwrap();
    let journal = journal(root.path());
    let original = request();
    journal.prepare(&original).unwrap();
    let pending = path(root.path(), "pending");
    let alias = root.path().join("linked-record");
    fs::hard_link(&pending, &alias).unwrap();
    let bytes = fs::read(&alias).unwrap();
    assert_invalid(&journal);
    assert_eq!(
        journal
            .resolve(&original, Resolution::VerifiedAndPinnedCommit)
            .unwrap_err()
            .kind(),
        io::ErrorKind::InvalidData
    );
    assert_eq!(fs::read(&pending).unwrap(), bytes);
    assert_eq!(fs::read(&alias).unwrap(), bytes);
    fs::remove_file(alias).unwrap();
    assert!(journal.pending().unwrap().unwrap() == original);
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
        MutationKey { action: 33, ..key },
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
