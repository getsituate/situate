//! Build requests and expected replies for docker-smoke.sh without giving the fixture a bearer.
use std::{fs, num::NonZeroU64, path::PathBuf};

use ring::signature::{Ed25519KeyPair, KeyPair};
use situate_sync_protocol::{
    DeviceRecord, EntryBody, EntryReceipt, GenesisAttachment, GenesisRequest, GenesisSubmission,
    Head, PublicationRequest, ReservationReceipt, ReservationRejection, ReservationRequest,
    ReservationResponse, RetainedUnitRequest, Scope, StagedUnitRequest, Transition, UnitPosition,
    create_recovery, seal,
};

fn main() {
    let dir = PathBuf::from(std::env::args_os().nth(1).expect("fixture directory"));
    let read = |name| fs::read(dir.join(name)).unwrap();
    let write = |name: &str, data: Vec<u8>| fs::write(dir.join(name), data).unwrap();
    let reserve = ReservationRequest::decode(&read("reserve")).unwrap();
    let service = reserve.service();
    let identity = ReservationRequest::Identify { service };
    let ReservationResponse::Identity(owner) =
        ReservationResponse::decode(identity, &read("owner")).unwrap()
    else {
        panic!("missing session identity")
    };
    let ReservationResponse::Receipt(ReservationReceipt::Committed { copy }) =
        ReservationResponse::decode(reserve, &read("reserved")).unwrap()
    else {
        panic!("missing reservation")
    };
    let scope = Scope {
        service,
        account: owner.account,
        copy,
    };
    write(
        "copy",
        uuid::Uuid::from_bytes(*copy.as_bytes())
            .to_string()
            .into_bytes(),
    );

    let key = Ed25519KeyPair::from_seed_unchecked(&[7; 32]).unwrap();
    let signing_key = key.public_key().as_ref().try_into().unwrap();
    let epoch = NonZeroU64::MIN;
    let secret = [3; 32];
    let (_, recovery) = create_recovery(&scope, epoch, epoch, &secret, &signing_key).unwrap();
    let mut hpke_key = [0; 32];
    hpke_key[0] = 9;
    let sign = |operation, transition| {
        EntryBody {
            actor: owner.device,
            operation: [operation; 32],
            transition,
        }
        .sign(&scope, &key)
        .unwrap()
    };
    let entry = sign(
        2,
        Transition::Genesis {
            creator: DeviceRecord {
                device: owner.device,
                signing_key,
                hpke_key,
            },
            record_hash: recovery.record.hash(&scope),
            restart: None,
        },
    );
    let previous = entry.hash(&scope);
    let attachment = GenesisAttachment {
        record: recovery.record,
        ciphertext: &recovery.ciphertext,
    };
    let genesis = GenesisRequest::Submit(Box::new(
        GenesisSubmission::new(scope, entry, attachment).unwrap(),
    ));
    write("genesis", genesis.encode());
    write(
        "genesis.reply",
        EntryReceipt::Committed {
            entry_hash: previous,
        }
        .encode(&genesis)
        .unwrap(),
    );

    let revision = [4; 32];
    let stage = |name: &str, position| {
        let unit = seal(&scope, epoch, &secret, revision, position, name.as_bytes()).unwrap();
        let id = unit.reference.id;
        let put = StagedUnitRequest::Put {
            scope,
            id,
            bytes: &unit.bytes,
        };
        write(name, put.encode().unwrap());
        write(
            &format!("{name}.reply"),
            put.encode_reference(unit.reference).unwrap(),
        );
        let download = RetainedUnitRequest { scope, id };
        write(&format!("{name}.get"), download.encode());
        write(
            &format!("{name}.get.reply"),
            download.encode_unit(&unit.bytes).unwrap(),
        );
        unit.reference
    };
    let manifest = stage("manifest", UnitPosition::Manifest);
    let payload = stage("payload", UnitPosition::Payload(0));
    let abandoned = stage("abandoned", UnitPosition::Payload(1));
    write(
        "inspect",
        StagedUnitRequest::Inspect {
            scope,
            id: abandoned.id,
        }
        .encode()
        .unwrap(),
    );
    stage("overflow", UnitPosition::Payload(2));
    let head = Head::new(revision, manifest, vec![payload], None, [1; 20]).unwrap();
    for (name, operation) in [("incomplete", 5), ("publish", 6)] {
        let entry = sign(
            operation,
            Transition::Publication {
                counter: NonZeroU64::MIN,
                previous,
                head: head.clone(),
            },
        );
        let receipt = if name == "publish" {
            EntryReceipt::Committed {
                entry_hash: entry.hash(&scope),
            }
        } else {
            EntryReceipt::Rejected(ReservationRejection::MissingMaterial)
        };
        let request = PublicationRequest::publish(scope, entry).unwrap();
        let lookup = PublicationRequest::read_receipt(scope, request.operation());
        write(name, request.encode());
        write(
            &format!("{name}.reply"),
            request.encode_receipt(receipt).unwrap(),
        );
        write(&format!("{name}.receipt"), lookup.encode());
        write(
            &format!("{name}.receipt.reply"),
            lookup.encode_receipt(receipt).unwrap(),
        );
    }
}
