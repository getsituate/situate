"""Generate synthetic restart verification carrier vectors using cbor2."""

from uuid import UUID

from generate import emit, encode


def main():
    scope = [bytes(range(32)), UUID("00112233-4455-4677-8899-aabbccddeeff").bytes,
             UUID("fedcba98-7654-4210-b123-456789abcdef").bytes]
    successor = UUID("00000000-0000-4000-8000-000000000001").bytes
    target = [b"C" * 32, successor, b"H" * 32]
    transaction = b"V" * 32
    expires = 4_294_967_296

    def record(name, action, payload):
        emit(name, encode([1, scope, action, payload]))

    record("start", 53, target)
    record("issued", 53, [transaction, expires])
    record("verify", 54, [transaction, b"001234"])
    record("checked", 54, [])
    record("bad_code", 54, [transaction, b"0x1234"])
    record("text_code", 54, [transaction, "001234"])
    record("status", 56, target)
    record("absent", 56, [0])
    for state in range(5):
        record(f"state_{state}", 56, [1, transaction, expires, state])
    record("same_copy", 53, [target[0], scope[2], target[2]])


if __name__ == "__main__":
    main()
