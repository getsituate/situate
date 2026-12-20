"""Exercise a local Linux backend image behind the private gateway, without external mail."""

import argparse
import base64
from contextlib import closing
from http.client import HTTPSConnection, HTTPException
import json
import os
from pathlib import Path
import re
import secrets
import signal
import ssl
import subprocess
import tempfile
import time

from host.runtime import database_info


ROOT = Path(__file__).resolve().parents[2]
HOST = ROOT / "infrastructure/backend/host"
EMAIL = "owner@example.test"
SENDER = "sync@example.test"
HEX = r"[0-9a-f]{64}"


def require(condition, message):
    if not condition:
        raise RuntimeError(message)


def fixtures(directory):
    def openssl(*args):
        subprocess.run(["openssl", *args], cwd=directory, check=True, timeout=30,
                       env={"PATH": os.environ["PATH"]}, capture_output=True)

    key = ["-newkey", "rsa:2048", "-nodes"]
    openssl("req", "-x509", *key, "-days", "1", "-subj", "/CN=Smoke CA", "-keyout", "ca.key", "-out", "ca.pem",
            "-addext", "basicConstraints=critical,CA:TRUE", "-addext", "keyUsage=critical,keyCertSign",
            "-addext", "subjectKeyIdentifier=hash")
    openssl("req", "-new", *key, "-subj", "/CN=mailpit",
            "-keyout", "smtp.key", "-out", "smtp.csr")
    (directory / "extensions").write_text(
        "subjectAltName=DNS:mailpit\nextendedKeyUsage=serverAuth\nauthorityKeyIdentifier=keyid:always\n"
    )
    openssl("x509", "-req", "-in", "smtp.csr", "-CA", "ca.pem", "-CAkey", "ca.key", "-CAcreateserial",
            "-days", "1", "-extfile", "extensions", "-out", "smtp.pem")
    ca = ssl.PEM_cert_to_DER_cert((directory / "ca.pem").read_text())
    password = secrets.token_hex(32)
    (directory / "auth").write_text(f"smoke:{password}\n")
    hosted = directory / "hosted.json"
    hosted.write_text(json.dumps({
        "trusted_peer": "172.30.94.2", "allowed_emails": [EMAIL],
        "smtp": {"host": "mailpit", "port": 1025, "sender": SENDER,
                 "username": "smoke", "password": password,
                 "ca_der_base64": base64.b64encode(ca).decode()},
    }))
    hosted.chmod(0o444)  # The non-root service sees only this file, not its private parent.
    gate = directory / "gate"
    gate.mkdir()
    gate.chmod(0o755)


def mailpit(directory):
    local = (ROOT / "services/backend/compose.yaml").read_text()
    image, = re.findall(r"^\s*image: (axllent/mailpit:[\w.]+@sha256:[0-9a-f]{64})$", local, re.M)
    return {
        "image": image, "pull_policy": "never", "networks": ["smtp"],
        "command": ["--smtp-require-tls", "--smtp-tls-cert", "/smtp.pem",
                    "--smtp-tls-key", "/smtp.key", "--smtp-auth-file", "/auth"],
        "volumes": [f"{directory / name}:/{name}:ro" for name in ("auth", "smtp.key", "smtp.pem")],
    }


class Stack:
    def __init__(self, directory, image):
        self.directory = directory
        self.project = "hosted-smoke-" + secrets.token_hex(12)
        self.image = image
        self.env = {"PATH": os.environ["PATH"], "HOME": str(directory),
                    **{name: secrets.token_hex(32) for name in ("CODE_KEY", "DB_PASSWORD", "PROBE_KEY")}}
        self.file = directory / "compose.yaml"

    def docker(self, *args):
        result = subprocess.run(["docker", "--host", "unix:///var/run/docker.sock", *args],
                                cwd=self.directory, env=self.env, stdin=subprocess.DEVNULL,
                                capture_output=True, text=True, timeout=180, check=True)
        return result.stdout.strip()

    def compose(self, *args):
        return self.docker("compose", "--env-file", "/dev/null", "-p", self.project,
                           "-f", str(self.file), *args)

    def configure(self):
        identity = self.docker("image", "inspect", "--format", "{{.Os}}:{{.Id}}", self.image)
        require(identity == "linux:" + self.image, "Expected the tested local Linux image.")
        fixtures(self.directory)
        self.file.write_bytes((HOST / "compose.yaml").read_bytes())
        config = json.loads(self.compose("config", "--format", "json", "--no-interpolate"))
        services = config["services"]
        require(set(services) == {"backend", "postgres", "gateway"}, "Unexpected hosted services.")
        backend, pg, gateway = (services[name] for name in ("backend", "postgres", "gateway"))
        backend["image"] = self.image
        backend["volumes"] = [f"{self.directory}/hosted.json:/run/hosted.json:ro"]
        pg["volumes"] = ["pgdata:/var/lib/postgresql/data"]
        gateway["ports"] = ["127.0.0.1::9443"]
        caddyfile = self.directory / "Caddyfile"
        caddyfile.write_bytes((HOST / "Caddyfile").read_bytes())
        caddyfile.chmod(0o644)
        gateway["volumes"] = ["./Caddyfile:/etc/caddy/Caddyfile:ro", "tls:/data",
                              f"{self.directory}/gate:/gate:ro"]
        config["volumes"] = {"pgdata": {}, "tls": {}}
        config["networks"]["smtp"]["internal"] = True
        services["mailpit"] = mailpit(self.directory)
        for name in ("postgres", "gateway", "mailpit"):
            ref = services[name]["image"]
            require(re.search(r"@sha256:" + HEX + "$", ref), "Expected digest-pinned dependencies.")
            self.docker("image", "inspect", "--format", "{{.Id}}", ref)
        self.file.write_text(json.dumps(config))
        rendered = json.loads(self.compose("config", "--format", "json"))
        for name in ("database", "ingress", "smtp"):
            require(rendered["networks"][name].get("internal"), "Expected isolated service networks.")
        existing = self.docker("volume", "ls", "--quiet", "--filter", f"name={self.project}")
        require(not existing, "Disposable project volumes already exist.")

    def replace(self, image):
        identity = self.docker("image", "inspect", "--format", "{{.Os}}:{{.Id}}", image)
        require(identity == "linux:" + image, "Expected the reviewed local Linux image.")
        (self.directory / "gate/admitted").unlink()
        config = json.loads(self.file.read_text())
        config["services"]["backend"]["image"] = image
        self.file.write_text(json.dumps(config))
        self.image = image
        before = self.store
        self.start(initialize=False)
        require(self.store == before, "Replacement changed the database identity, namespace or format.")
        self.admit()

    def start(self, initialize):
        if not initialize:
            self.compose("stop", "gateway", "backend")
        self.env["INITIALIZE"] = "--initialize" if initialize else ""
        up = ("up", "--wait", "--wait-timeout", "90", "--force-recreate", "--pull", "never", "--no-build")
        self.compose(*up, "postgres", "mailpit")
        self.compose(*up, "--no-deps", "backend", "gateway")
        cid = self.compose("ps", "--quiet", "backend")
        require(self.docker("inspect", "--format", "{{.Image}}", cid) == self.image,
                "Compose started a different backend image.")
        address = self.compose("port", "gateway", "9443")
        require(re.fullmatch(r"127\.0\.0\.1:[0-9]+", address), "Expected a loopback gateway.")
        self.port = int(address.split(":")[1])
        self.ready()
        pg = self.compose("ps", "--quiet", "postgres")
        self.store = database_info(pg, ROOT / "services/backend/src/catalog.sql")
        return self.store["namespace"]

    def ready(self):
        for _ in range(45):
            try:
                ca = self.compose("exec", "-T", "gateway", "cat", "/data/caddy/pki/authorities/local/root.crt")
                self.context = ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT)
                self.context.load_verify_locations(cadata=ca)
                self.request("/readyz", headers={"X-Situate-Probe": self.env["PROBE_KEY"]})
                break
            except (subprocess.CalledProcessError, OSError, HTTPException, RuntimeError):
                time.sleep(1)
        else:
            raise RuntimeError("Private HTTPS readiness check failed.")
        self.request("/readyz", expected=403)
        self.request("/healthz", expected=403)
        self.request("/healthz", headers={"X-Situate-Probe": self.env["PROBE_KEY"]})

    def connection(self, timeout=10):
        return HTTPSConnection("127.0.0.1", self.port, context=self.context, timeout=timeout)

    def request(self, path, body=None, headers=None, expected=200):
        with closing(self.connection()) as connection:
            connection.request("GET" if body is None else "POST", path, body, headers or {})
            response = connection.getresponse()
            require(response.status == expected, f"{path}: expected HTTP {expected}, got {response.status}.")
            return response.read()

    def account(self, route, payload, expected=200):
        body = self.request("/v1/account/" + route, json.dumps(payload),
                            {"Content-Type": "application/json"}, expected)
        if expected == 200:
            return json.loads(body)

    def inbox(self, path):
        return json.loads(self.compose("exec", "-T", "mailpit", "wget", "-qO-",
                                       "http://127.0.0.1:8025/api/v1/" + path))

    def admit(self):
        self.account("email-code", {"email": EMAIL}, 403)
        (self.directory / "gate/admitted").touch()
        self.request("/readyz")
        self.request("/healthz", expected=403)
        self.request("/v1/sync/events", expected=401)

    def sign_in(self):
        self.admit()
        self.account("email-code", {"email": "denied@example.test"}, 403)
        require(self.inbox("messages")["total"] == 0, "A denied request sent mail.")
        challenge = self.account("email-code", {"email": EMAIL})["challengeId"]
        for _ in range(10):
            messages = self.inbox("messages")["messages"]
            if messages:
                break
            time.sleep(0.5)
        require(len(messages) == 1, "Expected one sign-in message in Mailpit.")
        message = messages[0]
        require(message["From"]["Address"] == SENDER and [r["Address"] for r in message["To"]] == [EMAIL],
                "Unexpected sign-in mail envelope.")
        code = self.inbox("message/" + message["ID"])["Text"].strip()
        require(re.fullmatch(r"[0-9]{6}", code), "Expected one six-digit code.")
        device = {"deviceCredential": secrets.token_hex(32), "hostname": "smoke.test"}
        verified = self.account("verify-code", {**device, "email": EMAIL, "challengeId": challenge, "code": code})
        require(verified["kind"] == "creationRequired", "Expected a new account.")
        bearer = self.account("confirm-creation", {**device, "ticket": verified["ticket"]})["bearer"]
        require(re.fullmatch(HEX, bearer), "Unexpected session credential.")
        return {"Authorization": "Bearer " + bearer}

    def identity(self, namespace, session):
        envelope = bytes.fromhex("8401835820" + namespace + "f6f61834")
        reply = self.request("/v1/sync/records", envelope + b"\x80",
                             {**session, "Content-Type": "application/vnd.situate.sync+cbor"})
        require(len(reply) == 76 and reply.startswith(envelope + b"\x82\x50") and reply[59] == 0x50,
                "Invalid session identity record.")
        return reply

    def events(self, session):
        with closing(self.connection(timeout=30)) as connection:
            connection.request("GET", "/v1/sync/events", headers=session)
            response = connection.getresponse()
            require(response.status == 200 and response.headers.get_content_type() == "text/event-stream",
                    "Expected an authenticated event stream.")
            for frame in (b"event: ready\ndata: 1\n\n", b": keep-alive\n\n"):
                require(response.read(len(frame)) == frame, "Missing ready event or heartbeat.")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("image", help="local sha256:<64 lowercase hex digits> image ID")
    parser.add_argument("--previous", help="initialize with the previous image and rehearse rollback")
    args = parser.parse_args()
    images = [args.image] if args.previous is None else [args.image, args.previous]
    if len(set(images)) != len(images) or not all(re.fullmatch("sha256:" + HEX, image) for image in images):
        parser.error("Expected distinct full local image IDs.")
    signal.signal(signal.SIGTERM, terminate)
    with tempfile.TemporaryDirectory() as directory:
        stack = Stack(Path(directory), images[-1])
        stack.configure()
        try:
            namespace = stack.start(initialize=True)
            session = stack.sign_in()
            identity = stack.identity(namespace, session)
            for image in images:
                stack.replace(image)
                require(stack.identity(namespace, session) == identity, "Replacement changed the session identity.")
                stack.events(session)
        finally:
            stack.compose("down", "--volumes", "--timeout", "10")
    print("Hosted admission, TLS mail, session persistence, records and event stream passed.")
    print(json.dumps({key: stack.store[key] for key in ("postgres_version_num", "schema", "catalog_fingerprint")}))


def terminate(signum, _frame):
    raise SystemExit(128 + signum)


if __name__ == "__main__":
    main()
