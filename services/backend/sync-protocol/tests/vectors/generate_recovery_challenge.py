"""Write v1 recovery challenge vectors with cbor2==6.3.0 and cryptography==50.0.2.

From the crate: python3 tests/vectors/generate_recovery_challenge.py > tests/vectors/recovery_challenge_v1.txt
"""

from hashlib import sha256
from uuid import UUID

from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey
from cryptography.hazmat.primitives.asymmetric.x25519 import X25519PrivateKey
from cryptography.hazmat.primitives.ciphers.aead import ChaCha20Poly1305

from generate import emit, encode, hkdf


def main():
    scope = [bytes(range(32)), UUID("00112233-4455-4677-8899-aabbccddeeff").bytes,
             UUID("fedcba98-7654-4210-b123-456789abcdef").bytes]
    other_scope = [scope[0], scope[1], UUID("ab0abc00-0000-4000-8000-000000000000").bytes]
    secret = bytes(range(32))
    creator_key = Ed25519PrivateKey.from_private_bytes(b"G" * 32)
    genesis_key = creator_key.public_key().public_bytes_raw()
    creator_id = UUID("12345678-9abc-4def-8012-3456789abcde").bytes
    creator_hpke = X25519PrivateKey.from_private_bytes(b"H" * 32).public_key().public_bytes_raw()
    recipient_id = UUID("caa00000-0000-4000-8000-000000000000").bytes
    recipient_signing = Ed25519PrivateKey.from_private_bytes(b"N" * 32).public_key().public_bytes_raw()
    recipient_hpke = X25519PrivateKey.from_private_bytes(b"J" * 32).public_key().public_bytes_raw()
    recipient = [recipient_id, recipient_signing, recipient_hpke]
    operation = b"O" * 32
    emit("genesis_key", genesis_key)
    emit("recipient_id", recipient_id)
    emit("recipient_signing", recipient_signing)
    emit("recipient_hpke", recipient_hpke)
    emit("operation", operation)

    def scenario(prefix, scope, record_id, enclosed_key):
        def binding(domain, value):
            return encode([b"SITUATE-SYNC", 1, domain, scope, value])

        def digest(domain, value):
            return sha256(binding(domain, value)).digest()

        def derive(domain, value):
            return hkdf(secret, bytes(32), binding(domain, value), 32)

        def signed(body):
            return [body, creator_key.sign(binding(1, body))]

        signer = Ed25519PrivateKey.from_private_bytes(derive(13, [1, record_id]))
        header = [1, 1, record_id, signer.public_key().public_bytes_raw()]
        ciphertext = ChaCha20Poly1305(derive(14, header)).encrypt(
            bytes(12), encode([b"W" * 32, enclosed_key]), binding(15, header)
        )
        record = [header, digest(24, ciphertext)]
        record_hash = digest(16, record)
        genesis = signed([0, None, creator_id, b"I" * 32, 0,
                          [[creator_id, genesis_key, creator_hpke], record_hash, None]])
        head = [b"R" * 32, [b"M" * 32, 100, b"B" * 32], [], None, b"T" * 20]
        publication = signed([1, digest(2, genesis), creator_id, b"P" * 32, 4, [head]])
        challenge = [b"C" * 32, 1700000300, digest(2, publication), 1, 1, record_hash, recipient]
        for name, value in (
            ("scope", scope), ("attachment", [record, ciphertext]),
            ("genesis", genesis), ("publication", publication), ("challenge", challenge),
        ):
            emit(prefix + name, encode(value))
        if not prefix:
            message = binding(17, [operation, challenge])
            emit("message", message)
            emit("proof", signer.sign(message))
            emit("challenge_max_uints", encode([*challenge[:1], 2**64 - 1, challenge[2],
                                                 2**64 - 1, 2**64 - 1, *challenge[5:]]))
            emit("zero_epoch", encode([*challenge[:3], 0, *challenge[4:]]))
            emit("zero_generation", encode([*challenge[:4], 0, *challenge[5:]]))
            emit("short_pin", encode([*challenge[:2], bytes(31), *challenge[3:]]))
            emit("invalid_recipient", encode([*challenge[:6], [bytes(16), *recipient[1:]]]))
            emit("nonminimal_expiry", b"\x87" + encode(challenge[0]) + b"\x1b"
                 + challenge[1].to_bytes(8, "big") + b"".join(map(encode, challenge[2:])))

    scenario("", scope, b"D" * 32, genesis_key)
    scenario("other_", other_scope, b"D" * 32, genesis_key)
    scenario("wrong_g_", scope, b"E" * 32, recipient_signing)


if __name__ == "__main__":
    main()
