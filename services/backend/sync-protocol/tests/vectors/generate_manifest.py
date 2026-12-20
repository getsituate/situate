"""Write v1 manifest vectors with cbor2==6.3.0 and cryptography==50.0.2.

From the crate: python3 tests/vectors/generate_manifest.py > tests/vectors/manifest_v1.txt
"""

from hashlib import sha256
from uuid import UUID

from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey
from cryptography.hazmat.primitives.ciphers.aead import ChaCha20Poly1305

from generate import emit, encode, hkdf


def main():
    scope = [
        bytes(range(32)),
        UUID("00112233-4455-4677-8899-aabbccddeeff").bytes,
        UUID("fedcba98-7654-4210-b123-456789abcdef").bytes,
    ]
    epoch_key = bytes(range(32, 64))
    signer = Ed25519PrivateKey.from_private_bytes(b"G" * 32)
    public = signer.public_key().public_bytes_raw()
    actor = UUID("12345678-9abc-4def-8012-3456789abcde").bytes
    revision = b"R" * 32
    manifest_id = b"M" * 32

    def domain(tag, value):
        return encode([b"SITUATE-SYNC", 1, tag, scope, value])

    def digest(raw):
        return sha256(raw).digest()

    def signed(body):
        return [body, signer.sign(domain(1, body))]

    def seal(origin, unit_id, kind, index, plaintext, unit_scope=scope):
        header = [1, origin, unit_id, kind, index]
        info = encode([b"SITUATE-SYNC", 1, 18, unit_scope, header])
        aad = encode([b"SITUATE-SYNC", 1, 19, unit_scope, header])
        key = hkdf(epoch_key, bytes(32), info, 32)
        wire = encode([header, ChaCha20Poly1305(key).encrypt(bytes(12), plaintext, aad)])
        return wire, [unit_id, len(wire), digest(wire)]

    def payload(chunks, origin=revision):
        references = []
        for index, (id_byte, plaintext) in enumerate(chunks):
            _, reference = seal(origin, id_byte * 32, 1, index, plaintext)
            references.append([origin, reference])
        plaintext = b"".join(chunk for _, chunk in chunks)
        return [len(plaintext), digest(plaintext), references]

    emit("scope", encode(scope))
    emit("epoch_key", epoch_key)
    emit("genesis_key", public)
    hpke_key = bytes.fromhex("8520f0098930a754748b7ddcb43ef75a0dbf3a0d26381af4eba4a98eaa9b4e6a")
    record = [[1, 1, b"D" * 32, public], digest(domain(24, bytes(range(85))))]
    genesis = signed([0, None, actor, b"G" * 32, 0, [[actor, public, hpke_key], digest(domain(16, record)), None]])
    emit("record", encode(record))
    emit("genesis", encode(genesis))
    genesis_hash = digest(domain(2, genesis))

    first_pack = payload([(b"Z", b"ab"), (b"A", b"c")])
    second_pack = payload([(b"B", b"empty")])
    export = [256, 24, b"E" * 32, *payload([(b"C", b"portable bytes")])]
    retained = [[b"refs/test/one", bytes(20)], [b"refs/test/\xff", b"\x02" * 20]]
    manifest = [revision, None, 1, bytes(range(20)), retained, [first_pack, second_pack], []]
    refs = sorted([chunk[1] for entry in manifest[5] for chunk in entry[-1]])

    def publication(name, reference, payload_refs):
        entry = signed([1, genesis_hash, actor, b"P" * 32, 4, [[revision, reference, payload_refs, None, manifest[3]]]])
        emit(f"{name}_entry", encode(entry))
        return entry

    plaintext = encode(manifest)
    wire, reference = seal(revision, manifest_id, 0, 0, plaintext)
    emit("manifest", plaintext)
    emit("manifest_unit", wire)
    first_entry = publication("manifest", reference, refs)
    publication("missing_ref", reference, refs[1:])
    publication("wrong_ref_digest", reference, [[*refs[0][:2], bytes(32)], *refs[1:]])
    publication("wrong_ref_length", reference, [[refs[0][0], refs[0][1] + 1, refs[0][2]], *refs[1:]])
    publication("extra_ref", reference, [*refs, [b"\xff" * 32, 100, bytes(32)]])
    other_scope = [bytes(reversed(scope[0])), *scope[1:]]
    wire, reference = seal(revision, b"U" * 32, 0, 0, plaintext, other_scope)
    emit("wrong_scope_unit", wire)
    publication("wrong_scope", reference, refs)
    other_pack = payload([(b"v", b"abc")], b"S" * 32)
    for name, unit_id, value, payload_refs in (
        ("wrong_revision", b"V" * 32, [b"S" * 32, *manifest[1:5], [other_pack], []], [other_pack[2][0][1]]),
        ("wrong_parent", b"W" * 32, [revision, b"Q" * 32, *manifest[2:]], refs),
    ):
        wire, reference = seal(revision, unit_id, 0, 0, encode(value))
        emit(f"{name}_unit", wire)
        publication(name, reference, payload_refs)

    for name, value in (
        ("unknown_git", [*manifest[:2], 2, *manifest[3:]]),
        ("short_root", [*manifest[:3], bytes(19), *manifest[4:]]),
        ("long_retained_root", [*manifest[:4], [[retained[0][0], bytes(21)]], *manifest[5:]]),
        ("unsorted_refs", [*manifest[:4], retained[::-1], *manifest[5:]]),
        ("duplicate_pack", [*manifest[:5], [first_pack, first_pack], []]),
        ("legacy_export", [*manifest[:6], [export]]),
        ("legacy_segment", [*manifest[:5], [[*second_pack[:2], [[*second_pack[2][0], 0, 5, second_pack[1], 0]]]], []]),
        ("empty_packs", [*manifest[:5], [], []]),
        ("duplicate_export", [*manifest[:6], [export, [export[0], export[1] + 1, *export[2:]]]]),
        ("duplicate_unit", [*manifest[:5], [first_pack, [1, digest(b"c"), [first_pack[2][1]]]], []]),
        ("empty_chunks", [*manifest[:5], [[*second_pack[:2], []], first_pack], []]),
        ("huge_payload", [*manifest[:5], [[2**64 - 1, *first_pack[1:]]], []]),
        ("first_reuse", [*manifest[:5], [[*first_pack[:2], [[b"Q" * 32, first_pack[2][0][1]], first_pack[2][1]]]], []]),
    ):
        emit(name, encode(value))
    emit("noncanonical", b"\x98\x07" + encode(manifest)[1:])
    emit("huge_ref_count", b"\x87" + encode(manifest[:4])[1:] + b"\x9b" + b"\xff" * 8)
    later_revision = b"S" * 32
    first_hash = digest(domain(2, first_entry))

    def successor(name, unit_id, parent, new_packs):
        value = [later_revision, parent, 1, b"T" * 20, retained, new_packs, []]
        new_refs = sorted([chunk[1] for entry in new_packs for chunk in entry[-1]])
        wire, reference = seal(later_revision, unit_id, 0, 0, encode(value))
        entry = signed([2, first_hash, actor, b"L" * 32, 4, [[later_revision, reference, new_refs, manifest[3], value[3]]]])
        emit(f"{name}_unit", wire)
        emit(f"{name}_entry", encode(entry))
        return entry

    def relabel(entry):
        return [*entry[:-1], [[later_revision, ref] for _, ref in entry[-1]]]

    successor("later", b"N" * 32, revision, [first_pack, second_pack])
    successor("relabeled", b"O" * 32, revision, [relabel(first_pack), relabel(second_pack)])
    packs = [payload([(b"I", b"ab"), (b"J", b"c")], later_revision), payload([(b"K", b"empty")], later_revision)]
    second = successor("fresh_second", b"F" * 32, revision, packs)
    emit("fresh_second_hash", digest(domain(2, second)))
    successor("wrong_second_parent", b"Y" * 32, b"Q" * 32, packs)


if __name__ == "__main__":
    main()
