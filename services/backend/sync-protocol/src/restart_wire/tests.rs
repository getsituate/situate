use super::*;

#[test]
fn action_36_uses_canonical_arguments_and_the_management_digest_domain() {
    let scope = Scope {
        service: [0x11; 32],
        account: "00112233-4455-4677-8899-aabbccddeeff".parse().unwrap(),
        copy: "10213243-5465-4768-899a-abbccddeeff0".parse().unwrap(),
    };
    let actor = "01234567-89ab-4def-8123-456789abcdef".parse().unwrap();
    let request = RestartRequest::Reserve {
        scope,
        operation: [0x22; 32],
        old_tip: [0x33; 32],
        cutover: [0x44; 32],
    };
    let vectors = include_str!("../../tests/vectors/restart_v1.txt");
    let wire = crate::tests::fixture(vectors, "reserve");
    assert_eq!(request.encode(), wire);
    assert_eq!(RestartRequest::decode(&wire).unwrap(), request);
    assert_eq!(
        request.input_digest(actor).unwrap().as_slice(),
        crate::tests::fixture(vectors, "reserve_digest")
    );
    let mut extended = wire;
    extended.push(0);
    assert!(RestartRequest::decode(&extended).is_err());
}
