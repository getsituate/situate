use super::*;
use situate_sync_protocol::{Head, Transition};

const FIRST: [u8; 20] = [0x11; 20];
const SECOND: [u8; 20] = [0x22; 20];

fn head(entry: &SignedEntry) -> &Head {
    let Transition::Publication { head, .. } = &entry.body().transition else {
        panic!("expected publication")
    };
    head
}

#[test]
fn heads_require_a_nullable_base_and_a_nonzero_raw_target() {
    assert_eq!(
        SignedEntry::decode(&vector("legacy_head")),
        Err(Error::InvalidCbor)
    );
    for (name, base, target) in [
        ("publication", None, FIRST),
        ("second", Some(FIRST), SECOND),
    ] {
        let decoded = entry(name);
        assert_eq!(head(&decoded).git_base(), base);
        assert_eq!(head(&decoded).git_target(), target);
        assert_eq!(decoded.encode(), vector(name));
    }
    let mut bytes = vector("publication");
    let signature = bytes.split_off(bytes.len() - 66);
    bytes.truncate(bytes.len() - 22);
    let decode = |range: &[u8]| SignedEntry::decode(&[&bytes[..], range, &signature].concat());
    let invalid = [&[0x54][..], &[0; 20], &[0x54], &SECOND].concat();
    assert_eq!(decode(&invalid), Err(Error::InvalidHead));
    assert_eq!(
        decode(&[&[0xf6, 0x54][..], &[0; 20]].concat()),
        Err(Error::InvalidHead)
    );
    assert_eq!(
        decode(&[&[0xf6, 0x53][..], &[1; 19]].concat()),
        Err(Error::InvalidLength)
    );
    assert_eq!(
        decode(&[&[0xf6, 0x58, 20][..], &FIRST].concat()),
        Err(Error::InvalidCbor)
    );
}

#[cfg(feature = "client")]
mod signed {
    use super::*;
    use ring::signature::Ed25519KeyPair;
    use situate_sync_protocol::{
        EntryBody, OperationBinding, PublicationByteBudget, PublicationRoute,
        RecoveryReplacementRequest, VerifiedLog,
    };

    fn log() -> VerifiedLog {
        VerifiedLog::from_genesis(
            scope(),
            vector("rfc8032_key").try_into().unwrap(),
            &entry("genesis"),
            RecoveryRecord::decode(&vector("record")).unwrap(),
        )
        .unwrap()
    }

    fn sign(body: EntryBody) -> SignedEntry {
        body.sign(
            &scope(),
            &Ed25519KeyPair::from_seed_unchecked(&vector("rfc8032_seed")).unwrap(),
        )
        .unwrap()
    }

    fn publication(log: &VerifiedLog, base: Option<[u8; 20]>, target: [u8; 20]) -> SignedEntry {
        let name = if log.head().is_some() {
            "second"
        } else {
            "publication"
        };
        let mut body = entry(name).body().clone();
        let Transition::Publication {
            counter,
            previous,
            head,
        } = &mut body.transition
        else {
            unreachable!()
        };
        *counter = (log.tip().0 + 1).try_into().unwrap();
        *previous = log.tip().1;
        *head = Head::new(
            head.revision(),
            *head.manifest(),
            head.payload().to_vec(),
            base,
            target,
        )
        .unwrap();
        sign(body)
    }

    fn admit(log: &mut VerifiedLog, entry: &SignedEntry) -> Result<(), Error> {
        log.admit_publication(
            entry,
            entry.body().actor,
            OperationBinding::Unused,
            PublicationRoute::Ordinary,
            PublicationByteBudget::new(1_000_000),
            |_, _, unit| {
                Some(vector(match unit.id[0] {
                    b'M' => "manifest",
                    b'N' => "manifest2",
                    b'A' => "chunk1",
                    b'B' => "chunk2",
                    _ => panic!("unexpected unit"),
                }))
            },
        )
    }

    fn reject(log: &mut VerifiedLog, entry: &SignedEntry, error: Error) {
        let before = log.tip();
        assert_eq!(log.replay_publication(entry), Err(error));
        assert_eq!(admit(log, entry), Err(error));
        assert_eq!(log.tip(), before);
    }

    #[test]
    fn the_first_git_base_must_be_null() {
        let mut log = log();
        let wrong = publication(&log, Some(FIRST), SECOND);
        reject(&mut log, &wrong, Error::InvalidPredecessor);
    }

    #[test]
    fn signed_range_follows_the_last_publication_across_recovery_replacement() {
        let mut replayed = log();
        let mut log = log();
        let first = publication(&log, None, FIRST);
        admit(&mut log, &first).unwrap();
        let request = RecoveryReplacementRequest::decode(&vector("replacement_submit")).unwrap();
        let (replacement, attachment) = request.submission().unwrap();
        let mut body = replacement.body().clone();
        let Transition::RecoveryReplacement { previous, .. } = &mut body.transition else {
            unreachable!()
        };
        *previous = log.tip().1;
        let replacement = sign(body);
        log.replay_item(&replacement, Some(attachment.record))
            .unwrap();
        for base in [None, Some([3; 20])] {
            let wrong = publication(&log, base, SECOND);
            reject(&mut log, &wrong, Error::InvalidPredecessor);
        }
        let valid = publication(&log, Some(FIRST), SECOND);
        for (base, target) in [(FIRST, [4; 20]), ([4; 20], SECOND)] {
            let changed = publication(&log, Some(base), target);
            let forged =
                SignedEntry::from_parts(changed.body().clone(), *valid.signature()).unwrap();
            reject(&mut log, &forged, Error::InvalidSignature);
        }
        admit(&mut log, &valid).unwrap();
        assert_eq!(log.tip(), (3, valid.hash(&scope())));
        assert_eq!(log.head().unwrap().git_target(), SECOND);

        let first_revision = head(&first).revision();
        for (entry, record) in [
            (first, None),
            (replacement, Some(attachment.record)),
            (valid, None),
        ] {
            replayed
                .replay_item(&SignedEntry::decode(&entry.encode()).unwrap(), record)
                .unwrap();
        }
        assert_eq!(replayed.tip(), log.tip());
        assert_eq!(replayed.head(), log.head());
        assert_eq!(replayed.git_targets(), &[FIRST, SECOND]);
        assert_eq!(replayed.git_target_for(&first_revision), Some(FIRST));
        assert_eq!(
            replayed.git_target_for(&log.head().unwrap().revision()),
            Some(SECOND)
        );
    }
}
