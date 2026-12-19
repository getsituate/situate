"""Write v1 unit vectors to stdout using cbor2==6.3.0 and cryptography==50.0.2.

From the crate: python3 tests/vectors/generate.py > tests/vectors/v1.txt
"""

from hashlib import sha256
from uuid import UUID

from cbor2 import dumps
from cryptography.hazmat.primitives import hashes
from cryptography.hazmat.primitives.ciphers.aead import ChaCha20Poly1305
from cryptography.hazmat.primitives.kdf.hkdf import HKDF


def hkdf(ikm, salt, info, length):
    return HKDF(algorithm=hashes.SHA256(), length=length, salt=salt, info=info).derive(ikm)


def check_rfc_vectors():
    # RFC 5869, Appendix A.1.
    assert hkdf(bytes.fromhex("0b" * 22), bytes(range(13)), bytes(range(0xF0, 0xFA)), 42) == bytes.fromhex(
        "3cb25f25faacd57a90434f64d0362f2a2d2d0a90cf1a5a4c5db02d56ecc4c5bf"
        "34007208d5b887185865"
    )
    # RFC 8439, section 2.8.2.
    cipher = ChaCha20Poly1305(bytes(range(0x80, 0xA0)))
    assert cipher.encrypt(
        bytes.fromhex("070000004041424344454647"),
        b"Ladies and Gentlemen of the class of '99: If I could offer you only one tip for the future, sunscreen would be it.",
        bytes.fromhex("50515253c0c1c2c3c4c5c6c7"),
    ) == bytes.fromhex(
        "d31a8d34648e60db7b86afbc53ef7ec2a4aded51296e08fea9e2b5a736ee62d6"
        "3dbea45e8ca9671282fafb69da92728b1a71de0a9e060b2905d6a5b67ecd3b36"
        "92ddbd7f2d778b8c9803aee328091b58fab324e4fad675945585808b4831d7bc"
        "3ff4def08e4b7a9de576d26586cec64b61161ae10b594f09e26a7e902ecbd0600691"
    )


def emit(name, value):
    print(name, value.hex())


def encode(value):
    return dumps(value, canonical=True)


def unit_ref(unit_id, wire):
    return encode([unit_id, len(wire), sha256(wire).digest()])


def main():
    check_rfc_vectors()
    service = bytes(range(0x20))
    account = UUID("00112233-4455-4677-8899-aabbccddeeff").bytes
    copy = UUID("fedcba98-7654-4210-b123-456789abcdef").bytes
    scope = [service, account, copy]
    scope_cbor = encode(scope)
    emit("scope", scope_cbor)
    emit("scope_indefinite", b"\x9f" + scope_cbor[1:] + b"\xff")
    emit("scope_null_copy", encode([service, account, None]))
    emit("scope_bad_uuid", encode([service, bytes(16), copy]))
    emit("scope_text_uuid", encode([service, str(UUID(bytes=account)), copy]))
    emit("scope_wrong_service_length", encode([service[:-1], account, copy]))
    emit("scope_trailing", scope_cbor + b"\x00")

    epoch_key = bytes(range(0x20, 0x40))
    origin = bytes(range(0x40, 0x60))
    payload = b"synthetic pack chunk\x00\xff"
    emit("epoch_key", epoch_key)

    for name, header, plaintext in (
        ("payload", [24, origin, bytes(range(0x60, 0x80)), 1, 256], payload),
        (
            "manifest",
            [1, origin, bytes(range(0xA0, 0xC0)), 0, 0],
            encode([origin, None, 1, bytes(range(20)), [], [], []]),
        ),
    ):
        info = encode([b"SITUATE-SYNC", 1, 18, scope, header])
        aad = encode([b"SITUATE-SYNC", 1, 19, scope, header])
        key = hkdf(epoch_key, bytes(32), info, 32)
        cid = header[2]
        ct = ChaCha20Poly1305(key).encrypt(bytes(12), plaintext, aad)
        wire = encode([header, ct])
        emit(f"{name}_info", info)
        emit(f"{name}_aad", aad)
        emit(f"{name}_plaintext", plaintext)
        emit(f"{name}_ciphertext", ct)
        emit(f"{name}_unit", wire)
        emit(f"{name}_ref", unit_ref(cid, wire))

        if name != "payload":
            continue
        bad_tag = encode([header, ct[:-1] + bytes([ct[-1] ^ 1])])
        new_index = encode([header[:-1] + [257], ct])
        bad = {
            "trailing": wire + b"\x00",
            "indefinite_unit": b"\x9f" + wire[1:] + b"\xff",
            "long_unit_arity": b"\x98\x02" + wire[1:],
            "wrong_header_arity": encode([header + [0], ct]),
            "long_epoch": b"\x82\x85\x19\x00\x18" + wire[4:],
            "zero_epoch": encode([[0] + header[1:], ct]),
            "long_index": b"\x82" + encode(header)[:-3] + b"\x1a\x00\x00\x01\x00" + encode(ct),
            "missing_kind": encode([header[:3] + [None, 0], ct]),
            "unknown_kind": encode([header[:3] + [2, 0], ct]),
            "manifest_index": encode([header[:3] + [0, 1], ct]),
            "short_origin": encode([[header[0], origin[:-1], *header[2:]], ct]),
            "short_id": encode([[*header[:2], cid[:-1], *header[3:]], ct]),
            "long_ct_length": b"\x82" + encode(header) + bytes([0x59, 0, len(ct)]) + ct,
            "indefinite_ct": b"\x82" + encode(header) + b"\x5f" + encode(ct) + b"\xff",
            "huge_ct_length": b"\x82" + encode(header) + b"\x5b" + b"\xff" * 8 + ct,
            "short_ct": encode([header, ct[:15]]),
            "empty_chunk": encode([header, ChaCha20Poly1305(key).encrypt(bytes(12), b"", aad)]),
            "bad_tag": bad_tag,
            "rewritten_index": new_index,
        }
        for variant, malformed in bad.items():
            emit(variant, malformed)
        emit("bad_tag_ref", unit_ref(cid, bad_tag))
        emit("rewritten_index_ref", unit_ref(cid, new_index))
        emit("noncanonical_ref", unit_ref(cid, bad["long_epoch"]))
        emit("wrong_length_ref", encode([cid, len(wire) + 1, sha256(wire).digest()]))
        emit("ref_short_digest", encode([cid, len(wire), bytes(31)]))
        emit("ref_over_limit", encode([cid, 8 * 1024 * 1024 + 1, bytes(32)]))
        emit("ref_below_minimum", encode([cid, 90, bytes(32)]))
        emit(
            "ref_overlong_length",
            b"\x83" + encode(cid) + bytes([0x19, 0, len(wire)]) + encode(sha256(wire).digest()),
        )


if __name__ == "__main__":
    main()
