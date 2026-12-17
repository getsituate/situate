#![cfg(feature = "client")]

use std::cell::Cell;
use std::io::{self, Read, Seek};
use std::num::NonZeroU64;

use ring::signature::Ed25519KeyPair;
use sha2::{Digest as _, Sha256};
use situate_sync_protocol::assembly::{
    AssemblyError, AuthenticatedInventory, Descriptor, compress_segment,
};
use situate_sync_protocol::manifest::{Chunk, Export, Manifest, ManifestPolicy, Payload, Segment};
use situate_sync_protocol::{
    EntryBody, Error, Head, RecoveryRecord, Scope, SealedUnit, SignedEntry, Transition,
    UnitPosition, UnitRef, VerifiedLog, seal,
};

const EPOCH: NonZeroU64 = NonZeroU64::MIN;
const KEY: [u8; 32] = [9; 32];
const REVISION: [u8; 32] = [10; 32];
const PACK_BYTES: &[u8] = b"abcdefghijk";
const POLICY: ManifestPolicy<'static> = ManifestPolicy {
    max_manifest_bytes: 4096,
    max_retained_refs: 0,
    max_ref_name_bytes: 0,
    max_payload_bytes: 128,
    allows_retained_ref: &|_| false,
    supported_exports: &[(256, 24)],
};

fn fixture(name: &str) -> Vec<u8> {
    let hex = include_str!("vectors/manifest_v1.txt")
        .lines()
        .find_map(|line| {
            let (key, hex) = line.split_once(' ')?;
            (key == name).then_some(hex)
        })
        .unwrap();
    let (pairs, remainder) = hex.as_bytes().as_chunks::<2>();
    assert!(remainder.is_empty(), "odd-length fixture {name}");
    pairs
        .iter()
        .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
        .collect()
}

fn genesis() -> VerifiedLog {
    VerifiedLog::from_genesis(
        Scope::decode(&fixture("scope")).unwrap(),
        fixture("genesis_key").try_into().unwrap(),
        &SignedEntry::decode(&fixture("genesis")).unwrap(),
        RecoveryRecord::decode(&fixture("record")).unwrap(),
    )
    .unwrap()
}

fn publish(log: &mut VerifiedLog, pack: Payload, export: Option<Payload>) -> SealedUnit {
    publish_target(log, pack, export, None)
}

fn publish_target(
    log: &mut VerifiedLog,
    pack: Payload,
    export: Option<Payload>,
    target: Option<[u8; 20]>,
) -> SealedUnit {
    let mut refs: Vec<_> = std::iter::once(&pack)
        .chain(export.iter())
        .flat_map(|payload| payload.chunks.iter().map(|chunk| chunk.unit))
        .collect();
    refs.sort_unstable_by_key(|unit| unit.id);
    let manifest = Manifest {
        revision: REVISION,
        parent: None,
        active: [5; 20],
        retained: vec![],
        packs: vec![pack],
        exports: export
            .into_iter()
            .map(|payload| Export {
                format: 256,
                version: 24,
                id: [6; 32],
                payload,
            })
            .collect(),
    };
    let sealed = seal(
        log.scope(),
        EPOCH,
        &KEY,
        REVISION,
        UnitPosition::Manifest,
        &manifest.encode(&POLICY).unwrap(),
    )
    .unwrap();
    let mut head = Head::new(REVISION, sealed.reference, refs).unwrap();
    if let Some(target) = target {
        head = head.with_git_range(None, target).unwrap();
    }
    let entry = EntryBody {
        actor: log.creator().device,
        operation: [7; 32],
        transition: Transition::Publication {
            counter: EPOCH,
            previous: log.tip().1,
            head,
        },
    }
    .sign(
        log.scope(),
        &Ed25519KeyPair::from_seed_unchecked(&[b'G'; 32]).unwrap(),
    )
    .unwrap();
    log.replay_publication(&entry).unwrap();
    sealed
}

fn payload(units: &[SealedUnit], plaintext: &[u8]) -> Payload {
    Payload {
        byte_length: plaintext.len() as u64,
        digest: Sha256::digest(plaintext).into(),
        chunks: units
            .iter()
            .map(|unit| Chunk {
                origin: REVISION,
                unit: unit.reference,
                segment: None,
            })
            .collect(),
    }
}

fn pack_units(scope: &Scope) -> [SealedUnit; 2] {
    std::array::from_fn(|index| {
        let bytes = [b"abcdefgh".as_slice(), b"ijk"][index];
        seal(
            scope,
            EPOCH,
            &KEY,
            REVISION,
            UnitPosition::Payload(index as u64),
            bytes,
        )
        .unwrap()
    })
}

#[test]
fn git_range_requires_the_signed_workspace_commit_and_no_separate_exports() {
    use situate_sync_protocol::manifest::ManifestError;
    for (target, mixed) in [([5; 20], false), ([6; 20], false), ([5; 20], true)] {
        let mut log = genesis();
        let pack = payload(&pack_units(log.scope()), PACK_BYTES);
        let export = mixed.then(|| {
            let unit = seal(
                log.scope(),
                EPOCH,
                &KEY,
                REVISION,
                UnitPosition::Payload(2),
                b"notes",
            )
            .unwrap();
            payload(&[unit], b"notes")
        });
        let unit = publish_target(&mut log, pack, export, Some(target));
        let result =
            Manifest::open_current(&log.manifest_head().unwrap(), &KEY, &unit.bytes, &POLICY);
        if mixed || target != [5; 20] {
            assert_eq!(result, Err(ManifestError::HeadMismatch));
        } else {
            assert_eq!(result.unwrap().active, target);
        }
    }
}

#[test]
fn opens_one_bounded_deflate_stream_and_rejects_trailing_or_excess_bytes() {
    let body = [b'x'; 96];
    let compressed = compress_segment(&body).unwrap();
    assert!(compressed.len() < body.len());
    for (length, trailing) in [(96, false), (96, true), (95, false)] {
        let mut log = genesis();
        let mut encoded = compressed.to_vec();
        if trailing {
            encoded.push(0);
        }
        let unit = seal(
            log.scope(),
            EPOCH,
            &KEY,
            REVISION,
            UnitPosition::Payload(0),
            &encoded,
        )
        .unwrap();
        let mut pack = payload(std::slice::from_ref(&unit), &body[..length]);
        pack.chunks[0].segment = Some(Segment {
            position: 0,
            byte_length: length,
            digest: pack.digest,
            deflated: true,
        });
        let manifest = publish(&mut log, pack, None);
        let head = log.manifest_head().unwrap();
        let inventory =
            AuthenticatedInventory::open(&head, &KEY, &manifest.bytes, &POLICY).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let assembled = inventory.assemble(Descriptor::Pack(0), dir.path(), 128, |_| {
            Ok(io::Cursor::new(&unit.bytes))
        });
        if length == 96 && !trailing {
            let mut reader = inventory
                .open_assembled(Descriptor::Pack(0), assembled.unwrap())
                .unwrap();
            let mut got = Vec::new();
            reader.read_to_end(&mut got).unwrap();
            assert_eq!(got, body);
        } else {
            assert!(matches!(assembled, Err(AssemblyError::LengthMismatch)));
        }
    }
}

#[test]
fn assembles_pack_and_export_in_descriptor_order_into_private_handles() {
    let mut log = genesis();
    let pack = pack_units(log.scope());
    let export = [seal(
        log.scope(),
        EPOCH,
        &KEY,
        REVISION,
        UnitPosition::Payload(0),
        b"export",
    )
    .unwrap()];
    let sealed = publish(
        &mut log,
        payload(&pack, PACK_BYTES),
        Some(payload(&export, b"export")),
    );
    let context = log.manifest_head().unwrap();
    let inventory = AuthenticatedInventory::open(&context, &KEY, &sealed.bytes, &POLICY).unwrap();
    let dir = tempfile::tempdir().unwrap();
    for (selector, units, expected) in [
        (Descriptor::Pack(0), pack.as_slice(), PACK_BYTES),
        (
            Descriptor::Export(0),
            export.as_slice(),
            b"export".as_slice(),
        ),
    ] {
        let mut next = 0;
        let assembled = inventory
            .assemble(selector, dir.path(), expected.len() as u64, |reference| {
                let unit = &units[next];
                next += 1;
                assert_eq!(reference, &unit.reference);
                #[cfg(unix)]
                assert_eq!(dir.path().read_dir().unwrap().count(), 0);
                Ok(unit.bytes.as_slice())
            })
            .unwrap();
        assert_eq!(next, units.len());
        let mut reader = inventory.open_assembled(selector, assembled).unwrap();
        let mut bytes = Vec::new();
        reader.read_to_end(&mut bytes).unwrap();
        assert_eq!(bytes, expected);
        drop(reader);
        assert_eq!(dir.path().read_dir().unwrap().count(), 0);
    }
}

#[test]
fn refuses_to_read_matching_bytes_as_a_different_descriptor_or_signed_head() {
    let mut log = genesis();
    let pack = pack_units(log.scope());
    let export = seal(
        log.scope(),
        EPOCH,
        &KEY,
        REVISION,
        UnitPosition::Payload(0),
        PACK_BYTES,
    )
    .unwrap();
    let pack_descriptor = payload(&pack, PACK_BYTES);
    let export_descriptor = payload(std::slice::from_ref(&export), PACK_BYTES);
    assert_eq!(pack_descriptor.digest, export_descriptor.digest);
    let sealed = publish(
        &mut log,
        pack_descriptor.clone(),
        Some(export_descriptor.clone()),
    );
    let context = log.manifest_head().unwrap();
    let inventory = AuthenticatedInventory::open(&context, &KEY, &sealed.bytes, &POLICY).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let assemble = || {
        inventory
            .assemble(Descriptor::Pack(0), dir.path(), 128, |reference| {
                Ok(pack
                    .iter()
                    .find(|unit| unit.reference == *reference)
                    .unwrap()
                    .bytes
                    .as_slice())
            })
            .unwrap()
    };
    let export = inventory
        .assemble(Descriptor::Export(0), dir.path(), 128, |_| {
            Ok(export.bytes.as_slice())
        })
        .unwrap();
    assert!(matches!(
        inventory.open_assembled_pack(0, export),
        Err(AssemblyError::DescriptorMismatch)
    ));
    let mut verified = inventory.open_assembled_pack(0, assemble()).unwrap();
    assert_eq!(verified.byte_length(), 11);
    let mut bytes = Vec::new();
    verified.read_to_end(&mut bytes).unwrap();
    assert_eq!(bytes, PACK_BYTES);
    verified.rewind().unwrap();
    let mut bytes = [0; 11];
    verified.read_exact(&mut bytes).unwrap();
    assert_eq!(&bytes, PACK_BYTES);
    drop(verified);
    assert_eq!(dir.path().read_dir().unwrap().count(), 0);

    let mut fork = genesis();
    let fork_sealed = publish(&mut fork, pack_descriptor, Some(export_descriptor));
    let fork_context = fork.manifest_head().unwrap();
    let fork_inventory =
        AuthenticatedInventory::open(&fork_context, &KEY, &fork_sealed.bytes, &POLICY).unwrap();
    assert_eq!(fork_inventory.manifest(), inventory.manifest());
    assert!(matches!(
        fork_inventory.open_assembled_pack(0, assemble()),
        Err(AssemblyError::DescriptorMismatch)
    ));
    assert_eq!(dir.path().read_dir().unwrap().count(), 0);
}

#[test]
fn interrupted_incremental_assembly_never_returns_a_payload() {
    let mut log = genesis();
    let units = pack_units(log.scope());
    let sealed = publish(&mut log, payload(&units, PACK_BYTES), None);
    let context = log.manifest_head().unwrap();
    let inventory = AuthenticatedInventory::open(&context, &KEY, &sealed.bytes, &POLICY).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let begin = || {
        inventory
            .plan(Descriptor::Pack(0), PACK_BYTES.len() as u64)
            .unwrap()
            .begin(dir.path())
            .unwrap()
    };
    let [first, second] = units;
    assert!(matches!(
        begin().append(&second.bytes),
        Err(AssemblyError::Unit(_))
    ));
    let partial = begin().append(&first.bytes).unwrap();
    assert_eq!(partial.next_unit(), Some(&second.reference));
    assert!(matches!(
        partial.finish(),
        Err(AssemblyError::LengthMismatch)
    ));
    assert_eq!(dir.path().read_dir().unwrap().count(), 0);
    let complete = begin()
        .append(&first.bytes)
        .unwrap()
        .append(&second.bytes)
        .unwrap();
    assert!(complete.next_unit().is_none());
    let mut reader = inventory
        .open_assembled_pack(0, complete.finish().unwrap())
        .unwrap();
    let mut bytes = Vec::new();
    reader.read_to_end(&mut bytes).unwrap();
    assert_eq!(bytes, PACK_BYTES);
}

#[test]
fn refuses_incomplete_swapped_modified_or_overlong_sealed_units() {
    let mut log = genesis();
    let units = pack_units(log.scope());
    let sealed = publish(&mut log, payload(&units, PACK_BYTES), None);
    let context = log.manifest_head().unwrap();
    let inventory = AuthenticatedInventory::open(&context, &KEY, &sealed.bytes, &POLICY).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let [first, second] = &units;
    let substitute = seal(
        log.scope(),
        EPOCH,
        &KEY,
        REVISION,
        UnitPosition::Payload(1),
        b"ijk",
    )
    .unwrap();
    let mut modified = second.bytes.clone();
    *modified.last_mut().unwrap() ^= 1;
    for (last, expected) in [
        (
            &second.bytes[..second.bytes.len() - 1],
            Error::InvalidLength,
        ),
        (&modified, Error::DigestMismatch),
        (&substitute.bytes, Error::UnitIdMismatch),
    ] {
        let mut offered = [first.bytes.as_slice(), last].into_iter();
        let result = inventory.assemble(Descriptor::Pack(0), dir.path(), 128, |_| {
            Ok(offered.next().unwrap())
        });
        assert!(matches!(result, Err(AssemblyError::Unit(error)) if error == expected));
        assert_eq!(dir.path().read_dir().unwrap().count(), 0);
    }
    let result = inventory.assemble(Descriptor::Pack(0), dir.path(), 128, |_| {
        Ok(second.bytes.as_slice())
    });
    assert!(matches!(
        result,
        Err(AssemblyError::Unit(Error::InvalidLength))
    ));

    struct Counting<'a, R>(R, &'a Cell<usize>);
    impl<R: Read> Read for Counting<'_, R> {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            let count = self.0.read(buf)?;
            self.1.set(self.1.get() + count);
            Ok(count)
        }
    }
    let consumed = Cell::new(0);
    let result = inventory.assemble(Descriptor::Pack(0), dir.path(), 128, |_| {
        Ok(Counting(
            first.bytes.as_slice().chain(io::repeat(0)),
            &consumed,
        ))
    });
    assert!(matches!(
        result,
        Err(AssemblyError::Unit(Error::InvalidLength))
    ));
    assert_eq!(consumed.get(), first.reference.byte_length() + 1);
    assert_eq!(dir.path().read_dir().unwrap().count(), 0);
}

#[test]
fn rejects_signed_units_with_wrong_scope_epoch_origin_kind_or_index() {
    let scope = *genesis().scope();
    let other_scope = Scope {
        service: [2; 32],
        ..scope
    };
    for (scope, epoch, origin, position, error) in [
        (
            other_scope,
            EPOCH,
            REVISION,
            UnitPosition::Payload(0),
            Error::Authentication,
        ),
        (
            scope,
            NonZeroU64::new(2).unwrap(),
            REVISION,
            UnitPosition::Payload(0),
            Error::EpochMismatch,
        ),
        (
            scope,
            EPOCH,
            [8; 32],
            UnitPosition::Payload(0),
            Error::HeaderMismatch,
        ),
        (
            scope,
            EPOCH,
            REVISION,
            UnitPosition::Manifest,
            Error::HeaderMismatch,
        ),
        (
            scope,
            EPOCH,
            REVISION,
            UnitPosition::Payload(1),
            Error::HeaderMismatch,
        ),
    ] {
        let mut log = genesis();
        let unit = seal(&scope, epoch, &KEY, origin, position, PACK_BYTES).unwrap();
        let sealed = publish(
            &mut log,
            payload(std::slice::from_ref(&unit), PACK_BYTES),
            None,
        );
        let context = log.manifest_head().unwrap();
        let inventory =
            AuthenticatedInventory::open(&context, &KEY, &sealed.bytes, &POLICY).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let result = inventory.assemble(Descriptor::Pack(0), dir.path(), 128, |_| {
            Ok(unit.bytes.as_slice())
        });
        assert!(matches!(result, Err(AssemblyError::Unit(actual)) if actual == error));
        assert_eq!(dir.path().read_dir().unwrap().count(), 0);
    }
}

#[test]
fn drops_private_output_on_final_length_digest_and_input_failures() {
    let dir = tempfile::tempdir().unwrap();
    for (length, wrong_hash) in [(10, false), (12, false), (11, true)] {
        let mut log = genesis();
        let units = pack_units(log.scope());
        let mut pack = payload(&units, PACK_BYTES);
        pack.byte_length = length;
        if wrong_hash {
            pack.digest = [0; 32];
        }
        let sealed = publish(&mut log, pack, None);
        let context = log.manifest_head().unwrap();
        let inventory =
            AuthenticatedInventory::open(&context, &KEY, &sealed.bytes, &POLICY).unwrap();
        let mut offered = units.iter();
        let result = inventory.assemble(Descriptor::Pack(0), dir.path(), 128, |_| {
            Ok(offered.next().unwrap().bytes.as_slice())
        });
        if wrong_hash {
            assert!(matches!(result, Err(AssemblyError::DigestMismatch)));
        } else {
            assert!(matches!(result, Err(AssemblyError::LengthMismatch)));
        }
        assert_eq!(dir.path().read_dir().unwrap().count(), 0);

        let mut calls = 0;
        let result = inventory.assemble(Descriptor::Pack(0), dir.path(), 128, |_| {
            calls += 1;
            if calls == 1 {
                Ok(units[0].bytes.as_slice())
            } else {
                Err(io::Error::from(io::ErrorKind::ConnectionReset))
            }
        });
        assert!(
            matches!(result, Err(AssemblyError::Input(error)) if error.kind() == io::ErrorKind::ConnectionReset)
        );
        assert_eq!(dir.path().read_dir().unwrap().count(), 0);
    }
}

#[test]
fn refuses_over_budget_or_missing_descriptors_before_reading_any_units() {
    let mut log = genesis();
    let units = pack_units(log.scope());
    let sealed = publish(&mut log, payload(&units, PACK_BYTES), None);
    let context = log.manifest_head().unwrap();
    let inventory = AuthenticatedInventory::open(&context, &KEY, &sealed.bytes, &POLICY).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let missing_dir = dir.path().join("does-not-exist");
    let never_read =
        |_: &UnitRef| -> io::Result<io::Empty> { panic!("a unit was requested before preflight") };
    assert!(matches!(
        inventory.assemble(Descriptor::Pack(0), &missing_dir, 10, never_read),
        Err(AssemblyError::StagingLimit)
    ));
    assert!(matches!(
        inventory.assemble(Descriptor::Export(0), &missing_dir, 128, never_read),
        Err(AssemblyError::UnknownDescriptor)
    ));
    assert!(matches!(
        inventory.assemble(Descriptor::Pack(0), &missing_dir, 128, never_read),
        Err(AssemblyError::Staging(_))
    ));
}
