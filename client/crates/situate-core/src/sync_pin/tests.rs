use super::*;
use std::{fs, path::PathBuf, sync::Barrier, thread};

fn id(last: u8) -> Uuid {
    Uuid::from_u128(0x00112233_4455_4677_8899_aabbccddee00 + u128::from(last))
}

fn genesis() -> Pin {
    Pin {
        scope: PinScope {
            binding: Uuid::from_u128(42),
            service: [2; 32],
            account: id(1),
            copy: id(2),
            device: id(3),
        },
        genesis_key: [3; 32],
        counter: 0,
        entry_hash: [4; 32],
        epoch: NonZeroU64::MIN,
        recovery_generation: NonZeroU64::MIN,
        head_revision: None,
        key_ref: KeyRef::new(id(4)),
    }
}

fn published() -> Pin {
    Pin {
        counter: 1,
        entry_hash: [5; 32],
        head_revision: Some([6; 32]),
        ..genesis()
    }
}

fn store(root: &Path) -> PinStore {
    PinStore::open(root, genesis().scope).unwrap()
}

fn path(root: &Path, extension: &str) -> PathBuf {
    root.join(DIRECTORY)
        .join(format!("{}.{extension}", genesis().scope.binding))
}

#[test]
fn stable_decision_excludes_pin_writers_until_it_returns() {
    let root = tempfile::tempdir().unwrap();
    let pins = store(root.path());
    pins.initialize_new(&genesis()).unwrap();
    let lock = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(path(root.path(), "lock"))
        .unwrap();
    pins.with_stable_pin(|current| -> io::Result<()> {
        assert!(current == genesis());
        assert!(matches!(
            lock.try_lock(),
            Err(std::fs::TryLockError::WouldBlock)
        ));
        Ok(())
    })
    .unwrap();
    lock.try_lock().unwrap();
}

#[test]
fn nonblocking_decision_defers_to_a_held_pin_and_excludes_writers_during_apply() {
    let root = tempfile::tempdir().unwrap();
    let pins = store(root.path());
    pins.initialize_new(&genesis()).unwrap();
    let lock = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(path(root.path(), "lock"))
        .unwrap();
    lock.try_lock().unwrap();
    let busy: io::Result<()> =
        pins.try_with_stable_pin(|_| panic!("a busy pin cannot admit local writes"));
    assert_eq!(busy.unwrap_err().kind(), io::ErrorKind::WouldBlock);
    lock.unlock().unwrap();
    pins.compare_and_replace(&genesis(), &published()).unwrap();
    pins.try_with_stable_pin(|current| -> io::Result<()> {
        assert!(current == published());
        assert!(matches!(
            lock.try_lock(),
            Err(std::fs::TryLockError::WouldBlock)
        ));
        Ok(())
    })
    .unwrap();
    lock.try_lock().unwrap();
}

#[test]
fn close_pin_read_does_not_wait_for_a_writer() {
    let root = tempfile::tempdir().unwrap();
    let pins = store(root.path());
    pins.initialize_new(&genesis()).unwrap();
    let lock = pins.acquire().unwrap();
    assert!(matches!(pins.try_load(), Err(error) if error.kind() == io::ErrorKind::WouldBlock));
    drop(lock);
    assert!(pins.try_load().unwrap() == genesis());
}

#[test]
fn a_missing_returning_pin_cannot_be_replaced() {
    let root = tempfile::tempdir().unwrap();
    let first = store(root.path());
    first.initialize_new(&genesis()).unwrap();
    drop(first);
    let file = path(root.path(), "pin");
    fs::remove_file(&file).unwrap();

    let reopened = store(root.path());
    assert!(matches!(reopened.load(), Err(error) if error.kind() == io::ErrorKind::NotFound));
    assert_eq!(
        reopened
            .compare_and_replace(&genesis(), &published())
            .unwrap_err()
            .kind(),
        io::ErrorKind::NotFound
    );
    assert!(!file.exists());
}

#[test]
fn reopen_preserves_genesis_and_a_later_locked_checkpoint() {
    let root = tempfile::tempdir().unwrap();
    let first = store(root.path());
    first.initialize_new(&genesis()).unwrap();
    drop(first);

    let reopened = store(root.path());
    assert!(reopened.load().unwrap() == genesis());
    assert_eq!(reopened.load().unwrap().key_ref.unwrap().id(), id(4));
    assert_eq!(
        reopened.initialize_new(&published()).unwrap_err().kind(),
        io::ErrorKind::AlreadyExists
    );
    reopened
        .compare_and_replace(&genesis(), &published())
        .unwrap();
    let locked = Pin {
        counter: 3,
        entry_hash: [7; 32],
        epoch: NonZeroU64::new(2).unwrap(),
        recovery_generation: NonZeroU64::new(2).unwrap(),
        head_revision: Some([8; 32]),
        key_ref: None,
        ..published()
    };
    assert_eq!(
        reopened
            .compare_and_replace(
                &published(),
                &Pin {
                    key_ref: published().key_ref,
                    ..locked
                }
            )
            .unwrap_err()
            .kind(),
        io::ErrorKind::InvalidInput
    );
    reopened.compare_and_replace(&published(), &locked).unwrap();
    drop(reopened);
    assert!(store(root.path()).load().unwrap() == locked);
}

#[test]
fn rollback_fork_and_stale_expected_state_leave_exact_bytes_unchanged() {
    let root = tempfile::tempdir().unwrap();
    let store = store(root.path());
    let current = published();
    store.initialize_new(&current).unwrap();
    let pin = path(root.path(), "pin");
    let bytes = fs::read(&pin).unwrap();
    let fork = Pin {
        entry_hash: [9; 32],
        ..current
    };
    let next = Pin { counter: 2, ..fork };
    for rejected in [
        genesis(),
        fork,
        Pin {
            genesis_key: [9; 32],
            ..next
        },
        Pin {
            head_revision: None,
            ..next
        },
        Pin {
            key_ref: None,
            ..current
        },
    ] {
        assert_eq!(
            store
                .compare_and_replace(&current, &rejected)
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidInput
        );
    }
    let stale = Pin {
        key_ref: None,
        ..current
    };
    assert_eq!(
        store.compare_and_replace(&stale, &next).unwrap_err().kind(),
        io::ErrorKind::AlreadyExists
    );
    store.compare_and_replace(&current, &current).unwrap();
    assert_eq!(fs::read(pin).unwrap(), bytes);
}

#[test]
fn advancing_in_the_same_epoch_preserves_an_attached_key_reference() {
    let root = tempfile::tempdir().unwrap();
    let store = store(root.path());
    let current = published();
    let next = Pin {
        counter: current.counter + 1,
        entry_hash: [9; 32],
        ..current
    };
    store.initialize_new(&current).unwrap();
    for key_ref in [None, KeyRef::new(id(5))] {
        let altered = Pin { key_ref, ..next };
        assert_eq!(
            store
                .compare_and_replace(&current, &altered)
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidInput
        );
        assert!(store.load().unwrap() == current);
    }
    store.compare_and_replace(&current, &next).unwrap();
    assert!(store.load().unwrap() == next);
}

#[test]
fn same_tip_allows_only_the_first_key_reference() {
    let root = tempfile::tempdir().unwrap();
    let original = store(root.path());
    let locked = Pin {
        key_ref: None,
        ..published()
    };
    original.initialize_new(&locked).unwrap();
    let file = path(root.path(), "pin");
    let before = fs::read(&file).unwrap();
    let attached = published();
    for different_tip in [
        Pin {
            entry_hash: [9; 32],
            ..attached
        },
        Pin {
            genesis_key: [9; 32],
            ..attached
        },
        Pin {
            head_revision: Some([9; 32]),
            ..attached
        },
        Pin {
            recovery_generation: NonZeroU64::new(2).unwrap(),
            ..attached
        },
        Pin {
            counter: 2,
            ..attached
        },
    ] {
        assert_eq!(
            original
                .compare_and_replace(&locked, &different_tip)
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidInput
        );
    }
    assert_eq!(fs::read(&file).unwrap(), before);
    original.compare_and_replace(&locked, &attached).unwrap();
    drop(original);

    let reopened = store(root.path());
    assert!(reopened.load().unwrap() == attached);
    let replacement = Pin {
        key_ref: KeyRef::new(id(5)),
        ..attached
    };
    assert_eq!(
        reopened
            .compare_and_replace(&locked, &replacement)
            .unwrap_err()
            .kind(),
        io::ErrorKind::AlreadyExists
    );
    for changed in [replacement, locked] {
        assert_eq!(
            reopened
                .compare_and_replace(&attached, &changed)
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidInput
        );
    }
    reopened.compare_and_replace(&attached, &attached).unwrap();
    assert!(reopened.load().unwrap() == attached);
}

#[test]
fn independent_writers_compare_under_one_binding_lock() {
    let root = tempfile::tempdir().unwrap();
    let first = store(root.path());
    let second = store(root.path());
    first.initialize_new(&genesis()).unwrap();
    let a = published();
    let b = Pin {
        entry_hash: [17; 32],
        head_revision: Some([18; 32]),
        ..a
    };
    let ready = Barrier::new(2);
    let (a_result, b_result) = thread::scope(|scope| {
        let write = |store: &PinStore, candidate| {
            ready.wait();
            store.compare_and_replace(&genesis(), &candidate)
        };
        let writer = scope.spawn(move || write(&first, a));
        let b_result = write(&second, b);
        (writer.join().unwrap(), b_result)
    });
    let winner = match (a_result, b_result) {
        (Ok(()), Err(lost)) if lost.kind() == io::ErrorKind::AlreadyExists => a,
        (Err(lost), Ok(())) if lost.kind() == io::ErrorKind::AlreadyExists => b,
        results => panic!("expected one success and one stale comparison, got {results:?}"),
    };
    assert!(store(root.path()).load().unwrap() == winner);
}

#[test]
fn interrupted_staging_does_not_replace_the_saved_pin() {
    let root = tempfile::tempdir().unwrap();
    let original = store(root.path());
    original.initialize_new(&genesis()).unwrap();
    let saved = fs::read(path(root.path(), "pin")).unwrap();
    let staged = published().encode().unwrap();
    for bytes in [&staged[..12], staged.as_slice()] {
        let mut stage = original
            .dir
            .open_with(
                &original.stage,
                private_options().write(true).create_new(true),
            )
            .unwrap();
        stage.write_all(bytes).unwrap();
        stage.sync_all().unwrap();
        drop(stage);
        assert!(store(root.path()).load().unwrap() == genesis());
        assert!(!path(root.path(), "stage").exists());
        assert_eq!(fs::read(path(root.path(), "pin")).unwrap(), saved);
    }
    original
        .compare_and_replace(&genesis(), &published())
        .unwrap();
    assert!(store(root.path()).load().unwrap() == published());
}

#[cfg(target_vendor = "apple")]
#[test]
fn failed_flush_before_rename_keeps_old_pin_and_failed_flush_after_requires_reload() {
    let root = tempfile::tempdir().unwrap();
    let first = store(root.path());
    first.initialize_new(&genesis()).unwrap();
    let recording = crate::durable_storage::testing::start();
    recording.fail_after(0);
    assert!(first.compare_and_replace(&genesis(), &published()).is_err());
    drop(first);
    let reopened = store(root.path());
    assert!(reopened.load().unwrap() == genesis());

    recording.fail_after(1);
    assert!(
        reopened
            .compare_and_replace(&genesis(), &published())
            .is_err()
    );
    drop(reopened);
    let reopened = store(root.path());
    recording.fail_after(0);
    assert!(reopened.load().is_err());
    assert!(reopened.load().unwrap() == published());
}

#[test]
fn unknown_version_corrupt_and_wrong_size_records_remain_untouched() {
    let root = tempfile::tempdir().unwrap();
    let store = store(root.path());
    store.initialize_new(&genesis()).unwrap();
    let pin = path(root.path(), "pin");
    let good = fs::read(&pin).unwrap();
    let mut unknown = good.clone();
    unknown[8] = 2;
    let (body, digest) = unknown.split_at_mut(good.len() - CHECKSUM_BYTES);
    digest.copy_from_slice(&checksum(body).unwrap());
    let mut corrupt = good.clone();
    corrupt[160] ^= 1;
    let mut oversized = good.clone();
    oversized.push(0);
    for bytes in [unknown, corrupt, good[..good.len() - 1].to_vec(), oversized] {
        fs::write(&pin, &bytes).unwrap();
        assert_invalid(&store, &genesis());
        assert_eq!(fs::read(&pin).unwrap(), bytes);
    }
}

#[test]
fn every_scope_component_must_match() {
    let root = tempfile::tempdir().unwrap();
    let first = store(root.path());
    let pin = genesis();
    first.initialize_new(&pin).unwrap();
    let file = path(root.path(), "pin");
    let original = fs::read(&file).unwrap();
    let expected = pin.scope;
    let wrong_binding = PinScope {
        binding: id(5),
        ..expected
    };
    fs::copy(
        &file,
        root.path()
            .join(DIRECTORY)
            .join(format!("{}.pin", wrong_binding.binding)),
    )
    .unwrap();
    for scope in [
        wrong_binding,
        PinScope {
            service: [29; 32],
            ..expected
        },
        PinScope {
            account: id(6),
            ..expected
        },
        PinScope {
            copy: id(6),
            ..expected
        },
        PinScope {
            device: id(6),
            ..expected
        },
    ] {
        let wrong = Pin { scope, ..pin };
        assert_invalid(&PinStore::open(root.path(), scope).unwrap(), &wrong);
        assert_eq!(
            first.compare_and_replace(&pin, &wrong).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
    }
    assert_eq!(fs::read(&file).unwrap(), original);
}

#[test]
fn aliased_files_are_neither_read_nor_replaced() {
    let root = tempfile::tempdir().unwrap();
    let store = store(root.path());
    store.initialize_new(&genesis()).unwrap();
    let alias = root.path().join("alias");
    let pin = path(root.path(), "pin");
    let bytes = fs::read(&pin).unwrap();
    for name in ["pin", "lock"] {
        let file = path(root.path(), name);
        fs::hard_link(&file, &alias).unwrap();
        assert_invalid(&store, &genesis());
        fs::remove_file(&alias).unwrap();
    }
    let stage = path(root.path(), "stage");
    fs::hard_link(&pin, &stage).unwrap();
    assert_invalid(&store, &genesis());
    assert_eq!(fs::read(&stage).unwrap(), bytes);
    assert_eq!(fs::read(&pin).unwrap(), bytes);
}

#[cfg(unix)]
#[test]
fn a_symlink_is_not_treated_as_a_missing_pin() {
    let root = tempfile::tempdir().unwrap();
    let store = store(root.path());
    let pin = path(root.path(), "pin");
    let target = root.path().join("missing");
    std::os::unix::fs::symlink(&target, &pin).unwrap();
    assert_invalid(&store, &genesis());
    assert_eq!(fs::read_link(pin).unwrap(), target);
}

fn assert_invalid(store: &PinStore, pin: &Pin) {
    assert!(matches!(store.load(), Err(error) if error.kind() == io::ErrorKind::InvalidData));
    assert_eq!(
        store.initialize_new(pin).unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );
    let next = Pin {
        counter: 1,
        entry_hash: [99; 32],
        ..*pin
    };
    assert_eq!(
        store.compare_and_replace(pin, &next).unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );
}
