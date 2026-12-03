use std::io::Read;

use super::*;
use crate::sync_pack::{PackPreflight, preflight_ordinary_pack};

#[test]
fn ordinary_writer_enforces_count_and_exact_byte_budgets() {
    let source = tempfile::tempdir().unwrap();
    let stage = tempfile::tempdir().unwrap();
    let repository = Repository::init_bare(source.path()).unwrap();
    let database = repository.odb().unwrap();
    let mut ids = [
        repository.blob(b"first").unwrap(),
        repository.blob(b"second").unwrap(),
    ];
    ids.sort_unstable();
    let limits = PackPreflightLimits {
        pack_bytes: 4096,
        objects: 2,
        object_bytes: 6,
        inflated_bytes: 11,
    };
    let encode = |ids, limits| write_pack(&database, ids, stage.path(), limits);
    let mut pack = Vec::new();
    encode(&ids, limits)
        .unwrap()
        .read_to_end(&mut pack)
        .unwrap();
    assert_eq!(
        preflight_ordinary_pack(pack.as_slice(), limits).unwrap(),
        PackPreflight {
            objects: 2,
            inflated_bytes: 11
        }
    );
    let exact = PackPreflightLimits {
        pack_bytes: pack.len() as u64,
        ..limits
    };
    let mut repeated = Vec::new();
    encode(&ids, exact)
        .unwrap()
        .read_to_end(&mut repeated)
        .unwrap();
    assert_eq!(pack, repeated);
    for smaller in [
        PackPreflightLimits {
            pack_bytes: exact.pack_bytes - 1,
            ..exact
        },
        PackPreflightLimits {
            objects: 1,
            ..exact
        },
        PackPreflightLimits {
            object_bytes: 5,
            ..exact
        },
        PackPreflightLimits {
            inflated_bytes: 10,
            ..exact
        },
    ] {
        assert_eq!(
            encode(&ids, smaller).unwrap_err().kind(),
            io::ErrorKind::FileTooLarge
        );
        assert!(stage.path().read_dir().unwrap().next().is_none());
    }
}

#[test]
fn ordinary_writer_refuses_duplicates_and_noncanonical_order() {
    let source = tempfile::tempdir().unwrap();
    let stage = tempfile::tempdir().unwrap();
    let repository = Repository::init_bare(source.path()).unwrap();
    let database = repository.odb().unwrap();
    let mut ids = [
        repository.blob(b"first").unwrap(),
        repository.blob(b"second").unwrap(),
    ];
    ids.sort_unstable();
    for ids in [
        vec![],
        vec![ids[0], ids[0]],
        vec![ids[1], ids[0]],
        vec![Oid::ZERO_SHA1],
    ] {
        assert_eq!(
            write_pack(&database, &ids, stage.path(), NETWORK_PREFLIGHT_CAPS)
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidInput
        );
    }
    assert!(stage.path().read_dir().unwrap().next().is_none());
}

#[test]
fn ordinary_writer_checks_identity_before_emitting_the_entry() {
    let claimed = Oid::hash_object(ObjectType::Blob, b"other object").unwrap();
    let mut output = Vec::new();
    assert_eq!(
        write_entry(&mut output, claimed, PackObjectKind::Blob, b"notes")
            .unwrap_err()
            .kind(),
        io::ErrorKind::InvalidData
    );
    assert!(output.is_empty());
}
