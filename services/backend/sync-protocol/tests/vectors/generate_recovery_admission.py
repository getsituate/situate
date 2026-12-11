"""Write v1 recovery admission vectors with cbor2==6.3.0 and cryptography==50.0.2.

From the crate: python3 tests/vectors/generate_recovery_admission.py > tests/vectors/recovery_admission_v1.txt
"""

from hashlib import sha256
from pathlib import Path
from uuid import UUID

from cbor2 import loads
from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey
from cryptography.hazmat.primitives.asymmetric.x25519 import X25519PrivateKey

from generate import emit, encode


def main():
    log = dict(line.split() for line in Path(__file__).with_name("log_v1.txt").read_text().splitlines())
    scope = loads(bytes.fromhex(log["scope"]))
    first = loads(bytes.fromhex(log["publication"]))
    tip = bytes.fromhex(log["publication_hash"])
    record_hash = bytes.fromhex(log["record_hash"])

    def domain(tag, value, for_scope=scope):
        return encode([b"SITUATE-SYNC", 1, tag, for_scope, value])

    # RFC 8032 §7.1, test 2, the proof key used by the log vector's record.
    recovery_seed = bytes.fromhex("4ccd089b28ff96da9db6c346ec114e0f5b8a319f35aba624da8cf6ed4fb8a6fb")
    recovery = Ed25519PrivateKey.from_private_bytes(recovery_seed)
    emit("recovery_seed", recovery_seed)
    record = loads(bytes.fromhex(log["record"]))
    assert record[0][3] == recovery.public_key().public_bytes_raw()

    def device(id, seed):
        signer = Ed25519PrivateKey.from_private_bytes(bytes([seed]) * 32)
        hpke = X25519PrivateKey.from_private_bytes(bytes([seed + 1]) * 32)
        return signer, [UUID(id).bytes, signer.public_key().public_bytes_raw(), hpke.public_key().public_bytes_raw()]

    signer, recipient = device("00112233-0000-4000-8000-000000000001", 21)
    other_signer, other = device("00112233-0000-4000-8000-000000000002", 31)
    operation = first[0][3]
    challenge = [b"C" * 32, 1700000300, tip, 1, 1, record_hash, recipient]

    def signed(body, by=signer, for_scope=scope):
        return [body, by.sign(domain(1, body, for_scope))]

    def admit(challenge=challenge, recipient=recipient, by=signer, **changes):
        options = dict(counter=2, previous=tip, actor=recipient[0], operation=operation)
        options.update(changes)
        proof = recovery.sign(domain(17, [options["operation"], challenge]))
        return signed([*options.values(), 2, [challenge, proof, recipient]], by)

    entry = admit()
    entry_hash = sha256(domain(2, entry)).digest()
    wire = encode(entry)
    emit("admission", wire)
    emit("admission_message", domain(1, entry[0]))
    emit("admission_hash", entry_hash)
    emit("challenge", encode(challenge))
    emit("submit", encode([1, scope, 2, [entry, []]]))
    emit("submit_attachment", encode([1, scope, 2, [entry, [None]]]))
    emit("submit_wrong_kind", encode([1, scope, 2, [first, []]]))
    emit("committed", encode([1, scope, 2, [0, entry_hash]]))
    emit("unusable", encode([1, scope, 2, [1, 1]]))
    emit("lookup_unusable", encode([1, scope, 51, [1, 1]]))
    emit("lookup", encode([1, scope, 51, [2, operation]]))
    emit("lookup_pending", encode([1, scope, 51, [2]]))
    emit("nonminimal_counter", wire[:2] + b"\x18\x02" + wire[3:])
    emit("truncated_signature", wire[:-1])
    emit("null_predecessor", encode(admit(previous=None)))

    emit("wrong_signer", encode(signed(entry[0], other_signer)))
    emit("wrong_scope", encode(signed(entry[0], for_scope=[*scope[:2], other[0]])))
    emit("wrong_actor", encode(admit(actor=other[0])))
    emit("wrong_counter", encode(admit(counter=3)))
    emit("wrong_previous", encode(admit(previous=bytes(32))))
    emit("wrong_pin", encode(admit(challenge=[*challenge[:2], bytes(32), *challenge[3:]])))
    emit("wrong_epoch", encode(admit(challenge=[*challenge[:3], 2, *challenge[4:]])))
    emit("wrong_generation", encode(admit(challenge=[*challenge[:4], 2, *challenge[5:]])))
    emit("wrong_record", encode(admit(challenge=[*challenge[:5], bytes(32), recipient])))
    emit("wrong_recipient", encode(admit(challenge=[*challenge[:-1], other])))
    wrong_operation = [*entry[0][:3], bytes(32), *entry[0][4:]]
    emit("wrong_proof", encode(signed(wrong_operation)))
    fork = admit(operation=bytes(32))
    emit("fork", encode(fork))

    def next_admission(name, challenge_id, device, by):
        next_challenge = [challenge_id, challenge[1], entry_hash, 1, 1, record_hash, device]
        emit(name, encode(admit(next_challenge, device, by, counter=3, previous=entry_hash)))

    next_admission("reused_challenge", challenge[0], other, other_signer)
    next_admission("duplicate_operation", b"N" * 32, recipient, signer)
    next_admission("duplicate_id", b"N" * 32, [recipient[0], *other[1:]], other_signer)
    next_admission("duplicate_signing_key", b"N" * 32, [other[0], recipient[1], other[2]], signer)
    next_admission("duplicate_hpke_key", b"N" * 32, [*other[:2], recipient[2]], other_signer)
    next_admission("second_admission", b"N" * 32, other, other_signer)

    next_publication = loads(bytes.fromhex(log["second"]))[0]
    next_publication = [3, entry_hash, recipient[0], operation, 4, next_publication[5]]
    emit("member_publication", encode(signed(next_publication)))
    emit("member_publication_wrong_key", encode(signed(next_publication, other_signer)))


if __name__ == "__main__":
    main()
