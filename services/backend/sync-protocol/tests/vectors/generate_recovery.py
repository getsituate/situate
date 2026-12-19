#!/usr/bin/env python3
"""Generate synthetic v1 recovery envelope vectors (requires cbor2 and cryptography)."""

from hashlib import sha256

import cbor2
from cryptography.hazmat.primitives import hashes
from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey
from cryptography.hazmat.primitives.ciphers.aead import ChaCha20Poly1305
from cryptography.hazmat.primitives.kdf.hkdf import HKDF


def main():
    service = bytes([0x33] * 32)
    account = bytes.fromhex("00112233445546778899aabbccddeeff")
    copy = bytes.fromhex("10112233445546778899aabbccddeeff")
    scope = [service, account, copy]
    secret = bytes(range(32))
    record_id = bytes(range(32, 64))
    content_key = bytes([0x88] * 32)
    genesis_key = bytes.fromhex(
        "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a"
    )

    def binding(domain, value):
        return cbor2.dumps([b"SITUATE-SYNC", 1, domain, scope, value], canonical=True)

    def derive(domain, value):
        return HKDF(
            algorithm=hashes.SHA256(), length=32, salt=bytes(32), info=binding(domain, value)
        ).derive(secret)

    recovery_pk = Ed25519PrivateKey.from_private_bytes(
        derive(13, [2, record_id])
    ).public_key().public_bytes_raw()
    header = [1, 2, record_id, recovery_pk]
    ciphertext = ChaCha20Poly1305(derive(14, header)).encrypt(
        bytes(12), cbor2.dumps([content_key, genesis_key], canonical=True), binding(15, header)
    )
    record = [header, sha256(binding(24, ciphertext)).digest()]
    fixtures = {
        "record": cbor2.dumps(record, canonical=True),
        "record_hash": sha256(binding(16, record)).digest(),
        "ciphertext": ciphertext,
        "genesis_pub": genesis_key,
    }
    for key, value in fixtures.items():
        print(f"{key}={value.hex()}")


if __name__ == "__main__":
    main()
