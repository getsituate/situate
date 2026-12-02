use super::*;

fn fixture(name: &str) -> Vec<u8> {
    let hex = include_str!("../../tests/vectors/log_v1.txt")
        .lines()
        .find_map(|line| line.split_once(' ').filter(|(key, _)| *key == name))
        .unwrap()
        .1;
    (0..hex.len())
        .step_by(2)
        .map(|index| u8::from_str_radix(&hex[index..index + 2], 16).unwrap())
        .collect()
}

const ID: Id = [b'M'; 32];

#[test]
fn stages_complete_bytes_and_inspects_only_the_reference() {
    let scope = Scope::decode(&fixture("scope")).unwrap();
    let bytes = fixture("manifest");
    let reference = UnitRef::decode(&fixture("manifest_reference")).unwrap();
    let put = StagedUnitRequest::Put {
        scope,
        id: ID,
        bytes: &bytes,
    };
    let inspect = StagedUnitRequest::Inspect { scope, id: ID };
    for (name, request) in [("put_unit", put), ("inspect_unit", inspect)] {
        let wire = fixture(name);
        assert_eq!(request.encode().unwrap(), wire);
        assert_eq!(StagedUnitRequest::decode(&wire).unwrap(), request);
        let reply = fixture(&format!("{name}_reply"));
        assert_eq!(request.encode_reference(reference).unwrap(), reply);
        assert_eq!(request.decode_reference(&reply).unwrap(), reference);
    }
}

#[test]
fn ignores_no_extra_bytes_or_unsupported_cut() {
    let valid = fixture("put_unit");
    let mut trailer = valid.clone();
    trailer.push(0);
    let mut active_cut = valid.clone();
    active_cut.splice(74..75, [0x58, 0x20].into_iter().chain([0x42; 32]));
    for malformed in [
        trailer.as_slice(),
        active_cut.as_slice(),
        &valid[..valid.len() - 1],
    ] {
        assert!(StagedUnitRequest::decode(malformed).is_err());
    }
    let scope = Scope::decode(&fixture("scope")).unwrap();
    let bytes = vec![0; MAX_UNIT_BYTES + 1];
    let put = |bytes| StagedUnitRequest::Put {
        scope,
        id: ID,
        bytes,
    };
    assert!(matches!(put(&bytes).encode(), Err(Error::InvalidLength)));
    let allowed = &bytes[..MAX_UNIT_BYTES];
    let wire = put(allowed).encode().unwrap();
    assert_eq!(StagedUnitRequest::decode(&wire).unwrap(), put(allowed));
}

#[test]
fn refuses_same_id_receipts_for_different_action_scope_or_uploaded_bytes() {
    let wire = fixture("put_unit");
    let put = StagedUnitRequest::decode(&wire).unwrap();
    assert!(
        put.decode_reference(&fixture("inspect_unit_reply"))
            .is_err()
    );
    let mut wrong_scope = fixture("put_unit_reply");
    wrong_scope[5] ^= 1;
    assert!(put.decode_reference(&wrong_scope).is_err());
    let mut wrong_hash = fixture("put_unit_reply");
    *wrong_hash.last_mut().unwrap() ^= 1;
    assert!(matches!(
        put.decode_reference(&wrong_hash),
        Err(Error::DigestMismatch)
    ));
}
