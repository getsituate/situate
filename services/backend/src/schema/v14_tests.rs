use std::num::NonZeroU64;

use ring::signature::{Ed25519KeyPair, KeyPair};
use situate_sync_protocol::{
    DeviceRecord, EntryBody, EntryReceipt, GenesisAttachment, Head, PendingRecoveryReplacement,
    Scope, Transition, UnitPosition, VerifiedLog, create_recovery, seal,
};

use super::{DatabaseIdentity, Error, initialize_v13, read_namespace};
use crate::{
    Limits, Session, Store,
    postgres_fixture::{TestDatabase, connect},
};

#[test]
fn populated_v13_recovery_survives_upgrade_and_failed_backfill() {
    let database = TestDatabase::new();
    let mut pg = connect(database.url());
    let mut tx = pg.transaction().unwrap();
    let fingerprint = initialize_v13(&mut tx, Limits::default()).unwrap();
    tx.execute(
        "INSERT INTO store_format VALUES (1, 13, $1)",
        &[&fingerprint.as_slice()],
    )
    .unwrap();
    let service = read_namespace(&mut tx).unwrap();
    let account = "00000000-0000-4000-8000-000000000001";
    let device = "00000000-0000-4000-8000-000000000002";
    let copy = "00000000-0000-4000-8000-000000000003";
    let scope = Scope {
        service,
        account: account.parse().unwrap(),
        copy: copy.parse().unwrap(),
    };
    let session = Session {
        account: account.into(),
        device: device.into(),
        digest: [19; 32],
    };
    tx.execute("INSERT INTO accounts VALUES ($1)", &[&account])
        .unwrap();
    tx.execute(
        "INSERT INTO devices VALUES ($1, $2, $3)",
        &[&account, &device, &&[21_u8; 32][..]],
    )
    .unwrap();
    tx.execute(
        "INSERT INTO sessions VALUES ($1, $2, $3)",
        &[&session.digest.as_slice(), &account, &device],
    )
    .unwrap();
    tx.execute(
        "INSERT INTO v1_reservations VALUES ($1, $2, $3, $4, $5)",
        &[&copy, &account, &device, &&[22_u8; 32][..], &i64::MAX],
    )
    .unwrap();
    let signer = Ed25519KeyPair::from_seed_unchecked(&[7; 32]).unwrap();
    let signing_key = signer.public_key().as_ref().try_into().unwrap();
    let (_, envelope) = create_recovery(
        &scope,
        NonZeroU64::MIN,
        NonZeroU64::MIN,
        &[3; 32],
        &signing_key,
    )
    .unwrap();
    let mut hpke_key = [0; 32];
    hpke_key[0] = 9;
    let entry = EntryBody {
        actor: device.parse().unwrap(),
        operation: [11; 32],
        transition: Transition::Genesis {
            creator: DeviceRecord {
                device: device.parse().unwrap(),
                signing_key,
                hpke_key,
            },
            record_hash: envelope.record.hash(&scope),
            restart: None,
        },
    }
    .sign(&scope, &signer)
    .unwrap();
    let attachment = GenesisAttachment {
        record: envelope.record,
        ciphertext: &envelope.ciphertext,
    }
    .encode();
    let mut corrupted = attachment.clone();
    *corrupted.last_mut().unwrap() ^= 1;
    tx.execute("INSERT INTO v1_genesis (copy_id, operation, entry_hash, entry, attachment) VALUES ($1, $2, $3, $4, $5)",
        &[&copy, &entry.body().operation.as_slice(), &entry.hash(&scope).as_slice(), &entry.encode(), &corrupted]).unwrap();
    let revision = [15; 32];
    let manifest = seal(
        &scope,
        NonZeroU64::MIN,
        &[3; 32],
        revision,
        UnitPosition::Manifest,
        b"inventory",
    )
    .unwrap();
    let first = EntryBody {
        actor: entry.body().actor,
        operation: [12; 32],
        transition: Transition::Publication {
            counter: NonZeroU64::MIN,
            previous: entry.hash(&scope),
            head: Head::new(revision, manifest.reference, vec![]).unwrap(),
        },
    }
    .sign(&scope, &signer)
    .unwrap();
    let bytes = manifest.reference.byte_length();
    tx.execute(
        "INSERT INTO v1_staged_units (copy_id, id, byte_length, digest, expires_at, unit, retained)
                VALUES ($1, $2, $3, $4, $5, $6, true)",
        &[
            &copy,
            &manifest.reference.id.as_slice(),
            &(bytes as i32),
            &manifest.reference.digest.as_slice(),
            &i64::MAX,
            &manifest.bytes,
        ],
    )
    .unwrap();
    tx.execute(
        "UPDATE limits SET ciphertext_bytes = $1",
        &[&(bytes as i64)],
    )
    .unwrap();
    tx.execute("INSERT INTO v1_first_publications (copy_id, operation, input_digest, entry) VALUES ($1, $2, $3, $4)",
        &[&copy, &first.body().operation.as_slice(), &first.hash(&scope).as_slice(), &first.encode()]).unwrap();
    tx.commit().unwrap();

    let identity = || DatabaseIdentity::read(&mut connect(database.url())).unwrap();
    assert!(matches!(
        Store::migrate_v13_to_v14(database.url(), identity()),
        Err(Error::CorruptData)
    ));
    let rollback = pg.query_one("SELECT version, fingerprint, attachment,
        to_regclass('v1_recovery_replacements') IS NULL AND to_regclass('v1_genesis_recovery_records') IS NULL
        FROM store_format CROSS JOIN v1_genesis", &[]).unwrap();
    assert_eq!(rollback.get::<_, i32>(0), 13);
    assert_eq!(rollback.get::<_, &[u8]>(1), fingerprint);
    assert_eq!(rollback.get::<_, &[u8]>(2), corrupted);
    assert!(rollback.get::<_, bool>(3));
    pg.execute(
        "UPDATE v1_genesis SET attachment = $1 WHERE copy_id = $2",
        &[&attachment, &copy],
    )
    .unwrap();
    Store::migrate_v13_to_v14(database.url(), identity()).unwrap();
    Store::migrate_v14_to_v15(database.url(), identity()).unwrap();
    Store::migrate_v15_to_v16(database.url(), identity()).unwrap();
    let mut reopened = Store::open(database.url(), false).unwrap();
    let page = reopened
        .read_v1_member_log(&session, scope, None, 128)
        .unwrap();
    assert_eq!(
        page.entries,
        [
            (entry.clone(), Some(envelope.record)),
            (first.clone(), None)
        ]
    );
    assert_eq!(
        reopened
            .read_v1_retained_unit(&session, scope, manifest.reference.id)
            .unwrap(),
        Some(manifest.bytes.clone())
    );
    let persisted = pg
        .query_one(
            "SELECT attachment, record FROM v1_genesis JOIN v1_genesis_recovery_records USING (copy_id) WHERE copy_id = $1",
            &[&copy],
        )
        .unwrap();
    assert_eq!(persisted.get::<_, &[u8]>(0), attachment);
    assert_eq!(persisted.get::<_, &[u8]>(1), envelope.record.encode());

    let mut verified =
        VerifiedLog::from_genesis(scope, signing_key, &entry, envelope.record).unwrap();
    verified.replay(&first).unwrap();
    let confirmed = PendingRecoveryReplacement::prepare(
        &verified,
        entry.body().actor,
        &[3; 32],
        &manifest.bytes,
    )
    .unwrap()
    .confirm_saved(&verified, &signer)
    .unwrap();
    let (replacement, new_attachment) = confirmed.submission().unwrap();
    let expected = EntryReceipt::Committed {
        entry_hash: replacement.hash(&scope),
    };
    assert_eq!(
        reopened.replace_v1_recovery(&session, &confirmed).unwrap(),
        expected
    );
    drop(reopened);
    let mut reopened = Store::open(database.url(), false).unwrap();
    assert_eq!(
        reopened.replace_v1_recovery(&session, &confirmed).unwrap(),
        expected
    );
    let page = reopened
        .read_v1_member_log(&session, scope, None, 128)
        .unwrap();
    assert_eq!(
        page.entries,
        [
            (entry, Some(envelope.record)),
            (first, None),
            (replacement.clone(), Some(new_attachment.record))
        ]
    );
}
