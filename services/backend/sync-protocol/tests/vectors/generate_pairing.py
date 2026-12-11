"""Write v1 pairing vectors to stdout using cbor2==6.3.0.

From the crate: python3 tests/vectors/generate_pairing.py > tests/vectors/pairing_v1.txt
"""

from hashlib import sha256
from uuid import UUID

import cbor2


def main():
    scope = [bytes(range(32)),
             UUID("00112233-4455-4677-8899-aabbccddeeff").bytes,
             UUID("fedcba98-7654-4210-b123-456789abcdef").bytes]
    # Ed25519 and X25519 public keys from RFC 8032 and RFC 7748.
    approver = [UUID("12345678-9abc-4def-8012-3456789abcde").bytes,
                bytes.fromhex("d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a"),
                bytes.fromhex("8520f0098930a754748b7ddcb43ef75a0dbf3a0d26381af4eba4a98eaa9b4e6a")]
    recipient = [UUID("0fedcba9-8765-4321-8000-112233445566").bytes,
                 bytes.fromhex("3d4017c3e843895a92b70aa74d1b7ebc9c982ccf2ec4968cc0cd55f12af4660c"),
                 bytes.fromhex("de9edb7d7b7dc1b4d35b61c2ece435373f8343c85b78674dadfc7e146f882b4f")]
    context = [b"I" * 32, 1_800_000_600, b"P" * 32, 24, 256, approver, recipient]
    salt_a = bytes(range(32, 64))
    salt_b = bytes(range(64, 96))

    def encode(value):
        return cbor2.dumps(value, canonical=True)

    def domain(tag, value):
        return sha256(encode([b"SITUATE-SYNC", 1, tag, scope, value])).digest()

    commitment_a = domain(3, [context, 0, salt_a])
    commitment_b = domain(3, [context, 1, salt_b])
    transcript = domain(4, [context, commitment_a, commitment_b, salt_a, salt_b])
    digits = domain(5, transcript)[:4].hex().upper()
    wire = encode(context)
    vectors = {
        "scope": encode(scope),
        "context": wire,
        "salt_a": salt_a,
        "salt_b": salt_b,
        "commitment_a": commitment_a,
        "commitment_b": commitment_b,
        "transcript": transcript,
        "code": f"{digits[:4]}-{digits[4:]}".encode("ascii"),
        "wrong_arity": encode(context[:-1]),
        "wrong_type": encode([*context[:1], None, *context[2:]]),
        "short_pin": encode([*context[:2], context[2][:-1], *context[3:]]),
        "zero_epoch": encode([*context[:3], 0, *context[4:]]),
        "zero_generation": encode([*context[:4], 0, *context[5:]]),
        "invalid_uuid": encode([*context[:5], [bytes(16), *approver[1:]], recipient]),
        "short_key": encode([*context[:6], [*recipient[:2], recipient[2][:-1]]]),
        "indefinite_array": b"\x9f" + wire[1:] + b"\xff",
        "overlong_array": b"\x98\x07" + wire[1:],
        "overlong_epoch": (wire[:len(encode(context[:3]))] + b"\x19\x00\x18"
                           + wire[len(encode(context[:3])) + 2:]),
        "trailing_byte": wire + b"\x00",
    }
    for key, value in vectors.items():
        print(key, value.hex())


if __name__ == "__main__":
    main()
