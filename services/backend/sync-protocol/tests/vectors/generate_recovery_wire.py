"""Generate synthetic recovery carrier vectors from the independent challenge fixture."""

from pathlib import Path

import cbor2

from generate import emit, encode


def main():
    source = Path(__file__).with_name("recovery_challenge_v1.txt")
    values = {name: bytes.fromhex(value) for name, value in
              (line.split() for line in source.read_text().splitlines())}
    scope = cbor2.loads(values["scope"])
    challenge = cbor2.loads(values["challenge"])
    record, ciphertext = cbor2.loads(values["attachment"])
    genesis = cbor2.loads(values["genesis"])
    publication = cbor2.loads(values["publication"])

    def reply(name, action, payload):
        emit(name, encode([1, scope, action, payload]))

    reply("open", 49, [challenge[6]])
    reply("opening", 49, [challenge, record, ciphertext])
    reply("candidate_log", 41, [None, 128, 1, challenge[0]])
    reply("member_log", 41, [None, 128])
    reply("full_page", 41, [challenge[2], [[genesis, record], [publication, None]]])
    reply("unordered_page", 41, [challenge[2], [[publication, None], [genesis, record]]])
    reply("private_attachment", 41, [challenge[2], [[genesis, [record, ciphertext]]]])
    reply("wrong_purpose", 41, [None, 128, 0, challenge[0]])
    reply("empty_before_tip", 41, [challenge[2], []])


if __name__ == "__main__":
    main()
