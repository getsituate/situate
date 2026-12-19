"""Write synthetic v1 pairing envelopes with OpenSSL's HPKE implementation.

From the crate, with cryptography==50.0.2 and OpenSSL 3.5+:
python3 tests/vectors/generate_pairing_envelope.py /path/to/libcrypto > tests/vectors/pairing_envelope_v1.txt
"""

import ctypes as c
from hashlib import sha256
from pathlib import Path
import sys

from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey


class Suite(c.Structure):
    _fields_ = [(name, c.c_uint16) for name in ("kem", "kdf", "aead")]


def openssl_sealer(path):
    lib = c.CDLL(path)
    ptr, text, size, size_ptr = c.c_void_p, c.c_char_p, c.c_size_t, c.POINTER(c.c_size_t)

    def bind(name, result, *args):
        fn = getattr(lib, name)
        fn.restype = result
        fn.argtypes = args
        return fn

    new = bind("OSSL_HPKE_CTX_new", ptr, c.c_int, Suite, c.c_int, ptr, text)
    free = bind("OSSL_HPKE_CTX_free", None, ptr)
    private_key = bind("EVP_PKEY_new_raw_private_key_ex", ptr, ptr, text, text, text, size)
    free_key = bind("EVP_PKEY_free", None, ptr)
    auth = bind("OSSL_HPKE_CTX_set1_authpriv", c.c_int, ptr, ptr)
    ikme = bind("OSSL_HPKE_CTX_set1_ikme", c.c_int, ptr, text, size)
    encap = bind("OSSL_HPKE_encap", c.c_int, ptr, ptr, size_ptr, text, size, text, size)
    seal = bind("OSSL_HPKE_seal", c.c_int, ptr, ptr, size_ptr, text, size, text, size)

    def encrypt(sender_secret, recipient_public, seed, info, aad, plaintext):
        ctx = new(0 if sender_secret is None else 2, Suite(0x20, 1, 3), 0, None, None)
        assert ctx
        key = None
        try:
            if sender_secret is not None:
                key = private_key(None, b"X25519", None, sender_secret, len(sender_secret))
                assert key and auth(ctx, key) == 1
            assert ikme(ctx, seed, len(seed)) == 1
            enc, enc_len = c.create_string_buffer(32), size(32)
            ct, ct_len = c.create_string_buffer(len(plaintext) + 16), size(len(plaintext) + 16)
            assert encap(ctx, enc, c.byref(enc_len), recipient_public, len(recipient_public), info, len(info)) == 1
            assert seal(ctx, ct, c.byref(ct_len), aad, len(aad), plaintext, len(plaintext)) == 1
            return enc.raw[:enc_len.value], ct.raw[:ct_len.value]
        finally:
            free(ctx)
            if key:
                free_key(key)

    return encrypt


def byte_string(value):
    assert len(value) < 256
    header = bytes([0x40 + len(value)]) if len(value) < 24 else bytes([0x58, len(value)])
    return header + value


def array(*encoded):
    assert len(encoded) < 24
    return bytes([0x80 + len(encoded)]) + b"".join(encoded)


def main():
    encrypt = openssl_sealer(sys.argv[1])
    unhex = bytes.fromhex
    rfc_seed = unhex("938d3daa5a8904540bc24f48ae90eed3f4f7f11839560597b55e7c9598c996c0")
    # RFC 9180 Appendix A.2.3, sequence zero.
    assert encrypt(
        unhex("2def0cb58ffcf83d1062dd085c8aceca7f4c0c3fd05912d847b61f3e54121f05"),
        unhex("1a478716d63cb2e16786ee93004486dc151e988b34b475043d3e0175bdb01c44"),
        rfc_seed, b"Ode on a Grecian Urn", b"Count-0", b"Beauty is truth, truth beauty",
    ) == (
        unhex("f7674cc8cd7baa5872d1f33dbaffe3314239f6197ddf5ded1746760bfc847e0e"),
        unhex("ab1a13c9d4f01a87ec3440dbd756e2677bd2ecf9df0ce7ed73869b98e00c09be111cb9fdf077347aeb88e61bdf"),
    )

    phases = dict(line.split() for line in Path(__file__).with_name("pairing_v1.txt").read_text().splitlines())
    scope, context, transcript = (unhex(phases[k]) for k in ("scope", "context", "transcript"))
    approver = Ed25519PrivateKey.from_private_bytes(unhex("9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60"))
    recipient = Ed25519PrivateKey.from_private_bytes(unhex("4ccd089b28ff96da9db6c346ec114e0f5b8a319f35aba624da8cf6ed4fb8a6fb"))
    sender_secret = unhex("77076d0a7318a57d3c16c17251b26645df4c2f87ebc0992ab177fba51db92c2a")
    recipient_public = unhex("de9edb7d7b7dc1b4d35b61c2ece435373f8343c85b78674dadfc7e146f882b4f")
    recipient_secret = unhex("5dab087e624a8a4b79e17f8b83800ee66f3bb1292618b6fd1c2f8b27ff88e0eb")
    content, genesis, token = b"W" * 32, approver.public_key().public_bytes_raw(), b"U" * 32
    transcript = byte_string(transcript)

    def domain(tag, value):
        uint = bytes([tag]) if tag < 24 else bytes([0x18, tag])
        return array(byte_string(b"SITUATE-SYNC"), b"\x01", uint, scope, value)

    confirmation = recipient.sign(domain(25, array(context, transcript)))
    token_hash = sha256(domain(6, array(context, transcript, byte_string(token)))).digest()
    route = array(context, transcript, byte_string(confirmation), byte_string(token_hash))
    for key, value in (("confirmation", confirmation), ("content", content), ("genesis", genesis), ("token", token)):
        print(key, value.hex())
    for i, name in enumerate(("valid", "wrong_info", "wrong_aad", "wrong_mode", "wrong_sender", "wrong_token", "low_order_enc")):
        info = domain(8 if name == "wrong_info" else 7, route)
        aad = domain(7 if name == "wrong_aad" else 8, route)
        sender = {"wrong_mode": None, "wrong_sender": recipient_secret}.get(name, sender_secret)
        opened_token = b"X" * 32 if name == "wrong_token" else token
        plaintext = array(*(byte_string(value) for value in (content, genesis, opened_token)))
        enc, ct = encrypt(sender, recipient_public, bytes([i]) * 32, info, aad, plaintext)
        if name == "low_order_enc":
            enc = bytes(32)
        sealed = array(byte_string(enc), byte_string(ct))
        digest = byte_string(sha256(domain(9, sealed)).digest())
        sig = approver.sign(domain(10, array(route, digest)))
        print(name, array(array(route, digest, byte_string(sig)), sealed).hex())


if __name__ == "__main__":
    main()
