import base64
import hashlib
import json
from pathlib import Path
from queue import Empty, Queue
import socket
import ssl
import subprocess
import sys
from threading import Thread


ADDRESS = "Person+sync@example.test"
CHALLENGE = "0123456789abcdef0123456789abcdef"


def openssl(*args):
    return subprocess.check_output(["openssl", *args], stderr=subprocess.DEVNULL)


def authority(name):
    path = Path(name)
    path.mkdir(mode=0o700)
    ca, ca_key = str(path / "ca.pem"), str(path / "ca.key")
    leaf, leaf_key = str(path / "leaf.pem"), str(path / "leaf.key")
    request = str(path / "leaf.csr")
    config = path / "cert.cnf"
    config.write_text(
        "[req]\nprompt=no\ndistinguished_name=subject\n"
        "[subject]\nCN=Situate synthetic fixture\n"
        "[ca]\nbasicConstraints=critical,CA:TRUE\nkeyUsage=critical,keyCertSign\n"
        "[leaf]\nbasicConstraints=critical,CA:FALSE\nkeyUsage=critical,digitalSignature\n"
        "extendedKeyUsage=serverAuth\nsubjectAltName=IP:127.0.0.1\n",
        encoding="ascii",
    )
    openssl("req", "-x509", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:prime256v1",
            "-nodes", "-days", "1", "-subj", f"/CN=Situate synthetic CA {name}",
            "-config", str(config), "-extensions", "ca", "-keyout", ca_key, "-out", ca)
    openssl("req", "-new", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:prime256v1",
            "-nodes", "-config", str(config), "-keyout", leaf_key, "-out", request)
    openssl("x509", "-req", "-in", request, "-CA", ca, "-CAkey", ca_key, "-set_serial", "1",
            "-days", "1", "-extfile", str(config), "-extensions", "leaf", "-out", leaf)
    context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    context.load_cert_chain(leaf, leaf_key)
    return context, base64.b64encode(openssl("x509", "-in", ca, "-outform", "DER")).decode("ascii")


def serve(raw, context, mode, command, commands, original, protected):
    if context is None:
        incoming = raw.recv(4096)
        raw.sendall(b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
        return {"clientHello": incoming.startswith(b"\x16\x03")}, original

    try:
        connection = context.wrap_socket(raw, server_side=True)
    except ssl.SSLError as error:
        return {"accountRequest": False, "unknownCa": error.reason == "TLSV1_ALERT_UNKNOWN_CA"}, original
    with connection, connection.makefile("rb") as reader:
        method, route, _ = reader.readline().split()
        assert method == b"POST"
        headers = {}
        while line := reader.readline().strip():
            name, value = line.split(b":", 1)
            headers[name.lower()] = value.strip()
        body = reader.read(int(headers.get(b"content-length", b"0")))
        if route == b"/v1/sync/records" and lease_action(body):
            assert headers[b"authorization"] == b"Bearer " + b"ab" * 32
            assert headers[b"content-type"] == b"application/vnd.situate.sync+cbor"
            binding = body[:71] + body[73:]
            action = lease_action(body)
            if action == 57 and b"supersede" in protected:
                protected.remove(b"supersede")
                connection.sendall(b"HTTP/1.1 409 Conflict\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                return None, original
            if action == 57:
                protected.add(binding)
            else:
                assert binding in protected
                protected.remove(binding)
            connection.sendall(
                f"HTTP/1.1 200 OK\r\nContent-Type: application/vnd.situate.sync+cbor\r\nContent-Length: {len(body)}\r\n"
                "Connection: close\r\n\r\n".encode("ascii") + body
            )
            return None, original
        expected_mode, action, *args = command or commands.get(timeout=8)
        assert expected_mode == mode
        if action == "signout":
            assert route == b"/v1/account/sign-out-all"
            assert headers[b"authorization"] == b"Bearer " + b"ab" * 32
            assert not body
            connection.sendall(b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n")
            return {"signOut": True}, original
        if action == "records":
            expected, response = args
            assert route == b"/v1/sync/records"
            assert headers[b"authorization"] == b"Bearer " + b"ab" * 32
            assert headers[b"content-type"] == b"application/vnd.situate.sync+cbor"
            assert headers[b"accept"] == b"application/vnd.situate.sync+cbor"
            assert headers[b"accept-encoding"] == b"identity"
            assert b"content-encoding" not in headers
            if expected == "?":
                assert response == "hold"
                print(json.dumps({"body": body.hex()}))
                release, response = commands.get(timeout=8)
                assert release == "release"
            else:
                held = {"held": True}
                if expected == "digest":
                    assert response == "hold"
                    held["bodyDigest"] = hashlib.sha256(body).hexdigest()
                else:
                    assert body == bytes.fromhex(expected)
                if response == "hold" or response.startswith("hold:"):
                    print(json.dumps(held))
                    assert commands.get(timeout=8) == ["release"]
                    response = response.partition(":")[2]
            if response.startswith("supersede:"):
                protected.add(b"supersede")
                response = response.partition(":")[2]
            if response and response != "-":
                connection.sendall(bytes.fromhex(response))
            return {"recordRequest": True}, original
        if action == "account-deletion":
            target, expected, response = args
            assert route == b"/v1/account/deletion/" + target.encode("ascii")
            assert headers[b"authorization"] == b"Bearer " + b"ab" * 32
            assert headers[b"content-type"] == b"application/json"
            assert json.loads(body) == json.loads(bytes.fromhex(expected))
            if response != "-":
                connection.sendall(bytes.fromhex(response))
            return {"deletionRequest": True}, original
        body = json.loads(body)
        assert body["email"] == ADDRESS
        result = {"accountRequest": True}
        if action == "code":
            assert route == b"/v1/account/email-code"
            reply = {"challengeId": CHALLENGE}
        else:
            assert route == b"/v1/account/verify-code"
            assert body["challengeId"] == CHALLENGE and body["code"] == "123456"
            continuity = bytes.fromhex(body["deviceCredential"])
            assert len(continuity) == 32
            if original is None:
                original = continuity
            result["sameContinuity"] = original == continuity
            reply = {"kind": "signedIn", "bearer": "ab" * 32}
        payload = json.dumps(reply).encode("ascii")
        connection.sendall(
            f"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {len(payload)}\r\n"
            "Connection: close\r\n\r\n".encode("ascii") + payload
        )
        return result, original


def lease_action(body):
    if len(body) == 142 and body[:5] == b"\x84\x01\x83\x58\x20" and body[71] == 24:
        return body[72] if body[72] in (57, 58) else None
    return None


def read_commands(commands):
    for line in sys.stdin:
        commands.put(line.split())
    commands.put([])


def main():
    contexts = {name: authority(name) for name in ("a", "b")}
    continuity = None
    protected = set()
    commands = Queue()
    Thread(target=read_commands, args=(commands,), daemon=True).start()
    with socket.socket() as listener:
        listener.bind(("127.0.0.1", 0))
        listener.listen()
        listener.settimeout(0.05)
        print(json.dumps({"port": listener.getsockname()[1], **{name: ca for name, (_, ca) in contexts.items()}}))
        command = None
        while True:
            if command is None:
                try:
                    command = commands.get_nowait()
                except Empty:
                    pass
                if command == []:
                    return
            try:
                raw, _ = listener.accept()
            except TimeoutError:
                continue
            with raw:
                if command is None:
                    try:
                        command = commands.get(timeout=0.1)
                    except Empty:
                        pass
                    if command == []:
                        return
                mode = command[0] if command else "a"
                context = None if mode == "plain" else contexts[mode][0]
                raw.settimeout(4)
                result, continuity = serve(raw, context, mode, command, commands, continuity, protected)
            if result is not None:
                command = None
                print(json.dumps(result))


if __name__ == "__main__":
    main()
