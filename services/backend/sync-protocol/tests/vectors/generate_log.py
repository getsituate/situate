"""Write v1 log vectors to stdout using cbor2==6.3.0 and cryptography==50.0.2.

From the crate: python3 tests/vectors/generate_log.py > tests/vectors/log_v1.txt
"""

from hashlib import sha256
from uuid import UUID

from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey

from generate import emit, encode


def main():
    # RFC 8032, section 7.1, test 1.
    seed = bytes.fromhex("9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60")
    public = bytes.fromhex("d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a")
    signature = bytes.fromhex(
        "e5564300c360ac729086e2cc806e828a84877f1eb8e5d974d873e06522490155"
        "5fb8821590a33bacc61e39701cf9b46bd25bf5f0595bbe24655141438e7a100b"
    )
    signer = Ed25519PrivateKey.from_private_bytes(seed)
    assert signer.public_key().public_bytes_raw() == public
    assert signer.sign(b"") == signature
    for name, value in (("seed", seed), ("key", public), ("signature", signature)):
        emit(f"rfc8032_{name}", value)

    account = UUID("00112233-4455-4677-8899-aabbccddeeff").bytes
    copy = UUID("fedcba98-7654-4210-b123-456789abcdef").bytes
    scope = [bytes(range(32)), account, copy]
    actor = UUID("12345678-9abc-4def-8012-3456789abcde").bytes
    old_copy = UUID("ab0abc00-0000-4000-8000-000000000000").bytes
    restart = [old_copy, b"T" * 32, b"C" * 32]
    hpke_key = bytes.fromhex("8520f0098930a754748b7ddcb43ef75a0dbf3a0d26381af4eba4a98eaa9b4e6a")
    recovery_key = bytes.fromhex("3d4017c3e843895a92b70aa74d1b7ebc9c982ccf2ec4968cc0cd55f12af4660c")

    def domain(tag, value):
        return encode([b"SITUATE-SYNC", 1, tag, scope, value])

    def signed(body):
        return [body, signer.sign(domain(1, body))]

    def entry_vector(name, body):
        entry = signed(body)
        digest = sha256(domain(2, entry)).digest()
        emit(name, encode(entry))
        emit(f"{name}_message", domain(1, body))
        emit(f"{name}_hash", digest)
        return digest

    ct = bytes(range(85))
    record = [[1, 1, b"D" * 32, recovery_key], sha256(domain(24, ct)).digest()]
    record_hash = sha256(domain(16, record)).digest()
    emit("scope", encode(scope))
    emit("record", encode(record))
    emit("record_hash", record_hash)
    emit("ct_hash", record[1])
    emit("attachment", encode([record, ct]))
    creator = [actor, public, hpke_key]
    genesis = [0, None, actor, b"G" * 32, 0, [creator, record_hash, None]]
    genesis_hash = entry_vector("genesis", genesis)
    emit("genesis_submit", encode([1, scope, 0, [signed(genesis), [record, ct]]]))
    emit("genesis_committed", encode([1, scope, 0, [0, genesis_hash]]))
    emit("genesis_receipt_lookup", encode([1, scope, 51, [0, genesis[3]]]))
    emit("genesis_receipt_pending", encode([1, scope, 51, [2]]))
    emit("genesis_read_log", encode([1, scope, 41, [None, 128]]))
    emit("genesis_page", encode([1, scope, 41, [genesis_hash, [[signed(genesis), record]]]]))
    emit("genesis_empty_page", encode([1, scope, 41, [genesis_hash, []]]))
    restart_genesis = [*genesis[:5], [creator, record_hash, restart]]
    restart_hash = entry_vector("restart_genesis", restart_genesis)

    revision = b"R" * 32

    def unit(name, origin, id_byte, kind, index, epoch=1):
        unit_id = id_byte * 32
        wire = encode([[epoch, origin, unit_id, kind, index], bytes(range(24))])
        emit(name, wire)
        reference = [unit_id, len(wire), sha256(wire).digest()]
        if name == "manifest":
            emit("manifest_reference", encode(reference))
            emit("put_unit", encode([1, scope, 42, [None, unit_id, wire]]))
            emit("inspect_unit", encode([1, scope, 43, [unit_id]]))
            emit("put_unit_reply", encode([1, scope, 42, [reference]]))
            emit("inspect_unit_reply", encode([1, scope, 43, [reference]]))
            emit("read_unit", encode([1, scope, 44, [unit_id]]))
            emit("read_unit_reply", encode([1, scope, 44, [wire]]))
        return reference

    manifest = unit("manifest", revision, b"M", 0, 0)
    chunk1 = unit("chunk1", revision, b"A", 1, 0)
    chunk2 = unit("chunk2", revision, b"B", 1, 256)
    head = [revision, manifest, [chunk1, chunk2], None, b"\x11" * 20]
    publication = [1, genesis_hash, actor, b"G" * 32, 4, [head]]
    pub_hash = entry_vector("publication", publication)
    emit("publish", encode([1, scope, 4, [signed(publication), []]]))
    emit("publish_reply", encode([1, scope, 4, [0, pub_hash]]))
    emit("publish_lookup", encode([1, scope, 51, [4, publication[3]]]))
    emit("publish_missing", encode([1, scope, 51, [1, 2]]))
    first_log_item = [signed(genesis), record]
    published_log_item = [signed(publication), None]
    emit("published_log", encode([1, scope, 41, [pub_hash, [first_log_item, published_log_item]]]))
    emit("published_log_first_page", encode([1, scope, 41, [pub_hash, [first_log_item]]]))
    emit("published_log_next_page", encode([1, scope, 41, [pub_hash, [published_log_item]]]))
    emit("first_fork", encode(signed([*publication[:3], b"F" * 32, *publication[4:]])))
    entry_vector("restart_publication", [1, restart_hash, *publication[2:]])

    new_ct = ct[::-1]
    new_record = [[1, 2, b"E" * 32, public], sha256(domain(24, new_ct)).digest()]
    replacement = [2, pub_hash, actor, b"K" * 32, 3, [sha256(domain(16, new_record)).digest()]]
    replacement_hash = entry_vector("replacement", replacement)
    emit("replacement_submit", encode([1, scope, 3, [signed(replacement), [new_record, new_ct]]]))
    emit("replacement_lookup", encode([1, scope, 51, [3, replacement[3]]]))
    emit("replacement_reply", encode([1, scope, 3, [0, replacement_hash]]))
    emit("replacement_page", encode([1, scope, 41, [replacement_hash, [
        first_log_item, published_log_item, [signed(replacement), new_record],
    ]]]))

    next_revision = b"S" * 32
    manifest2 = unit("manifest2", next_revision, b"N", 0, 0)
    next_head = [next_revision, manifest2, [chunk2], head[4], b"\x22" * 20]
    second = [2, pub_hash, actor, b"O" * 32, 4, [next_head]]
    entry_vector("second", second)

    wrong_origin = unit("wrong_origin_unit", b"Z" * 32, b"X", 0, 0)
    wrong_kind = unit("wrong_kind_unit", revision, b"Y", 1, 0)
    wrong_epoch = unit("wrong_epoch_unit", revision, b"Z", 0, 0, epoch=2)
    for name, ref in (("wrong_origin", wrong_origin), ("wrong_kind", wrong_kind), ("wrong_epoch", wrong_epoch)):
        emit(name, encode(signed([*publication[:5], [[revision, ref, [], *head[3:]]]])))

    bad = {
        "unknown_kind": [*genesis[:4], 255, genesis[5]],
        "unimplemented_kind": [*genesis[:4], 5, genesis[5]],
        "replacement_null_parent": [2, None, *replacement[2:]],
        "genesis_parent": [0, bytes(32), *genesis[2:]],
        "genesis_counter": [1, *genesis[1:]],
        "publication_null_parent": [1, None, *publication[2:]],
        "publication_zero_counter": [0, *publication[1:]],
        "legacy_head": [*publication[:5], [head[:3]]],
        "head_unordered": [*publication[:5], [[revision, manifest, [chunk2, chunk1], *head[3:]]]],
        "head_duplicate": [*publication[:5], [[revision, manifest, [chunk1, chunk1], *head[3:]]]],
        "head_overlap": [*publication[:5], [[revision, manifest, [manifest], *head[3:]]]],
        "signed_gap": [3, *second[1:]],
        "signed_fork": [2, genesis_hash, *second[2:]],
        "signed_duplicate_operation": [*second[:3], publication[3], *second[4:]],
        "signed_duplicate_revision": [*second[:5], [[revision, manifest2, [], *next_head[3:]]]],
        "signed_payload_as_manifest": [*second[:5], [[next_revision, chunk1, [], *next_head[3:]]]],
        "signed_changed_payload": [*second[:5], [[next_revision, manifest2, [[chunk1[0], chunk1[1], bytes(32)]], *next_head[3:]]]],
        "signed_wrong_actor": [*second[:2], old_copy, *second[3:]],
        "signed_wrong_genesis_actor": [*genesis[:2], old_copy, *genesis[3:]],
        "signed_same_copy_restart": [*genesis[:5], [creator, record_hash, [copy, *restart[1:]]]],
        "signed_wrong_generation": [*genesis[:5], [creator, sha256(domain(16, [[1, 2, *record[0][2:]], record[1]])).digest(), None]],
        "signed_weak_hpke_key": [*genesis[:5], [[actor, public, bytes(32)], record_hash, None]],
    }
    for name, body in bad.items():
        emit(name, encode(signed(body)))
    emit("wrong_generation_record", encode([[1, 2, *record[0][2:]], record[1]]))

    # RFC 8032 point decoding: y=2 has no x, y=p+3 aliases the valid y=3,
    # and y=1 is the identity. Bind each descriptor to a valid genesis signature.
    modulus = 2**255 - 19
    for name, y in (("off_curve", 2), ("noncanonical", modulus + 3), ("small_order", 1)):
        bad_record = [[*record[0][:3], y.to_bytes(32, "little")], record[1]]
        emit(f"{name}_recovery_record", encode(bad_record))
        bad_record_hash = sha256(domain(16, bad_record)).digest()
        emit(f"{name}_recovery_genesis", encode(signed([*genesis[:5], [creator, bad_record_hash, None]])))

    emit("wrong_signer", encode([second, Ed25519PrivateKey.from_private_bytes(bytes(32)).sign(domain(1, second))]))
    wrong_scope = [scope[0], scope[1], old_copy]
    emit("wrong_scope_signature", encode([second, signer.sign(encode([b"SITUATE-SYNC", 1, 1, wrong_scope, second]))]))
    wire = encode(signed(genesis))
    emit("nonminimal_counter", wire[:2] + b"\x18\x00" + wire[3:])
    emit("truncated_signature", wire[:-1])
    emit("trailing_entry", wire + b"\xf6")
    emit("trailing_record", encode(record) + b"\xf6")
    emit("short_attachment", encode([record, ct[:-1]]))
    body_prefix = encode(publication)[:-len(encode(head[2:])) + 1]
    emit("huge_head_count", b"\x82" + body_prefix + b"\x9b" + b"\xff" * 8 + encode(bytes(64)))


if __name__ == "__main__":
    main()
