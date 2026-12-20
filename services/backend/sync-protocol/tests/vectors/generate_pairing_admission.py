"""Write synthetic pairing vectors using cryptography==50.0.2 and OpenSSL 3.5+.

python3 tests/vectors/generate_pairing_admission.py /path/to/libcrypto > tests/vectors/pairing_admission_v1.txt
"""

from copy import deepcopy
from hashlib import sha256
import sys
from uuid import UUID

from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey
from cryptography.hazmat.primitives.asymmetric.x25519 import X25519PrivateKey

from generate_pairing_envelope import array, byte_string, openssl_sealer


def encode(value):
    if value is None:
        return b"\xf6"
    if isinstance(value, bytes):
        return byte_string(value)
    if isinstance(value, list):
        return array(*(encode(slot) for slot in value))
    if value < 24:
        return bytes([value])
    if value < 256:
        return b"\x18" + bytes([value])
    return b"\x19" + value.to_bytes(2, "big")


def emit(name, value):
    print(name, value.hex())


def main():
    encrypt = openssl_sealer(sys.argv[1])
    scope = [bytes(range(32)), UUID("00112233-4455-4677-8899-aabbccddeeff").bytes,
             UUID("fedcba98-7654-4210-b123-456789abcdef").bytes]
    a = Ed25519PrivateKey.from_private_bytes(b"A" * 32)
    a_hpke = b"a" * 32
    approver = [UUID("12345678-9abc-4def-8012-3456789abcde").bytes,
                a.public_key().public_bytes_raw(),
                X25519PrivateKey.from_private_bytes(a_hpke).public_key().public_bytes_raw()]
    b = Ed25519PrivateKey.from_private_bytes(b"B" * 32)
    b_hpke = X25519PrivateKey.from_private_bytes(b"b" * 32)
    recipient = [UUID("abcdef00-0000-4000-8000-000000000000").bytes,
                 b.public_key().public_bytes_raw(), b_hpke.public_key().public_bytes_raw()]
    attempt, token, operation = b"A" * 32, b"U" * 32, b"O" * 32
    def domain(tag, value, s=scope):
        return encode([b"SITUATE-SYNC", 1, tag, s, value])

    def digest(tag, value):
        return sha256(domain(tag, value)).digest()

    def wire(name, action, payload):
        emit(name, encode([1, scope, action, payload]))

    record = [[1, 1, b"D" * 32, a.public_key().public_bytes_raw()], b"H" * 32]
    genesis_body = [0, None, approver[0], b"G" * 32, 0, [approver, digest(16, record), None]]
    genesis = [genesis_body, a.sign(domain(1, genesis_body))]
    previous = digest(2, genesis)
    head = [b"R" * 32, [b"M" * 32, 256, b"C" * 32], [], None, b"T" * 20]
    pub_body = [1, previous, approver[0], b"P" * 32, 4, [head]]
    publication = [pub_body, a.sign(domain(1, pub_body))]
    pin = digest(2, publication)
    context = [attempt, 1600, pin, 1, 1, approver, recipient]
    second_body = [2, pin, approver[0], b"Q" * 32, 4, [[b"r" * 32, [b"m" * 32, 256, b"c" * 32], [], head[4], b"U" * 20]]]
    emit("second", encode([second_body, a.sign(domain(1, second_body))]))

    def grant(context, approver, recipient, hpke, salts=(b"S" * 32, b"s" * 32), opening=token):
        commitments = [digest(3, [context, role, salt]) for role, salt in enumerate(salts)]
        transcript = digest(4, [context, *commitments, *salts])
        confirmation = recipient.sign(domain(25, [context, transcript]))
        route = [context, transcript, confirmation, digest(6, [context, transcript, opening])]
        sealed = list(encrypt(hpke, context[6][2], opening, domain(7, route), domain(8, route),
                              encode([b"W" * 32, a.public_key().public_bytes_raw(), opening])))
        sealed_hash = digest(9, sealed)
        approval = [route, sealed_hash, approver.sign(domain(10, [route, sealed_hash]))]
        return approval, sealed, [*commitments, *salts, confirmation, [approval, sealed]]

    def admission(context, approval, signer, *, operation=operation, opening=token, proof_op=None,
                  proof_scope=scope, outer_key=None, actor=None, counter=2, previous=pin):
        proof = [opening, signer.sign(domain(11, [proof_op or operation, digest(12, approval), opening], proof_scope))]
        body = [counter, previous, actor or context[6][0], operation, 1, [approval, proof]]
        return [body, (outer_key or signer).sign(domain(1, body))]

    approval, sealed, phases = grant(context, a, b, a_hpke)
    entry = admission(context, approval, b)
    tip = digest(2, entry)
    emit("entry", encode(entry))
    emit("entry_hash", tip)
    emit("recipient_hpke", b_hpke.private_bytes_raw())
    emit("genesis_key", a.public_key().public_bytes_raw())
    wire("admit", 1, [entry, []])
    wire("admitted", 1, [0, tip])
    wire("lookup_admission", 51, [1, operation])
    wire("admission_unknown", 51, [2])
    wire("cancel", 34, [operation, [attempt]])
    emit("cancel_hash", digest(23, [34, recipient[0], operation, [attempt]]))
    wire("cancelled", 34, [0, None])
    wire("lookup_cancel", 51, [34, operation])
    wire("cancel_outcome", 51, [0, None])
    wire("open", 45, [approver[0], recipient])
    wire("opened", 45, context)
    wire("inbox", 46, [None, 128])
    wire("inbox_page", 46, [context, [b"Z" * 32, *context[1:]]])
    wire("unordered_inbox", 46, [[b"Z" * 32, *context[1:]], context])
    wire("missing", 48, [])
    wire("written", 47, [])
    for phase, value in enumerate(phases):
        wire(f"write{phase}", 47, [attempt, phase, value])
        wire(f"read{phase}", 48, [attempt, phase])
        wire(f"phase{phase}", 48, [value])
    wire("candidate_log", 41, [None, 128, 0, attempt])
    wire("recovery_log", 41, [None, 128, 1, attempt])
    predecessor = [[genesis, record], [publication, None]]
    wire("candidate_page", 41, [pin, predecessor])
    wire("admitted_page", 41, [tip, [*predecessor, [entry, None]]])

    other_approval, other_sealed, _ = grant(context, a, b, a_hpke, (b"Z" * 32, b"s" * 32))
    wire("other_transcript", 47, [attempt, 5, [other_approval, other_sealed]])
    replacement, _, _ = grant(context, a, b, a_hpke, opening=b"V" * 32)
    emit("different_grant", encode(admission(context, replacement, b, opening=b"V" * 32)))
    corrupted = [approval, [sealed[0], bytes(len(sealed[1]))]]
    wire("corrupted_grant", 47, [attempt, 5, corrupted])
    for name, changes in {
        "wrong_token": {"opening": bytes(32)},
        "wrong_proof_operation": {"proof_op": b"X" * 32},
        "wrong_proof_scope": {"proof_scope": [b"x" * 32, *scope[1:]]},
        "wrong_outer_key": {"outer_key": a},
        "wrong_actor": {"actor": approver[0]},
        "wrong_previous": {"previous": bytes(32)},
    }.items():
        emit(name, encode(admission(context, approval, b, **changes)))
    for name, index in (("wrong_generation", 4), ("wrong_epoch", 3), ("wrong_pin", 2)):
        changed = context.copy()
        changed[index] = bytes(32) if index == 2 else 2
        other, _, _ = grant(changed, a, b, a_hpke)
        emit(name, encode(admission(changed, other, b)))
    for name, path in (("bad_confirmation", (0, 2)), ("bad_approval", (2,))):
        other = deepcopy(approval)
        if len(path) == 2:
            other[0][2] = bytes(64)
            other[2] = a.sign(domain(10, other[:2]))
        else:
            other[2] = bytes(64)
        emit(name, encode(admission(context, other, b)))
    wrong_approver = [approver[0], recipient[1], approver[2]]
    changed = [*context[:5], wrong_approver, recipient]
    other, _, _ = grant(changed, b, b, a_hpke)
    emit("wrong_roster_keys", encode(admission(changed, other, b)))

    c = Ed25519PrivateKey.from_private_bytes(b"C" * 32)
    c_pk = X25519PrivateKey.from_private_bytes(b"c" * 32).public_key().public_bytes_raw()
    new_recipient = [UUID("abcdef01-0000-4000-8000-000000000000").bytes, c.public_key().public_bytes_raw(), c_pk]
    for name, next_id in (("used_attempt", attempt), ("member_approver", b"N" * 32)):
        next_context = [next_id, 1600, tip, 1, 1, recipient, new_recipient]
        other, _, _ = grant(next_context, b, c, b_hpke.private_bytes_raw())
        emit(name, encode(admission(next_context, other, c, counter=3, previous=tip)))


if __name__ == "__main__":
    main()
