"""Exercise a local Linux backend image through the public and private gateways, without external mail."""

import argparse
import base64
from concurrent.futures import ThreadPoolExecutor
from contextlib import closing
from copy import copy, deepcopy
from http.client import HTTPSConnection, HTTPException
from http.cookies import SimpleCookie
import json
import os
from pathlib import Path
import re
import secrets
import select
import signal
import socket
import ssl
import subprocess
import tempfile
import time
import uuid

from host import runtime
from host.runtime import BACKEND_IP, GATEWAY_IP, database_info
from preflight import DIGEST, HEX_256, matches


ROOT = Path(__file__).resolve().parents[2]
HOST = ROOT / "infrastructure/backend/host"
EMAIL = "owner@example.test"
ADMIN_EMAIL = "staff@example.test"
SYNC = "sync.getsituate.com"
READY_FRAME = b"event: ready\ndata: 1\n\n"
ADMIN = "admin.getsituate.com"
ADMIN_HEADERS = {"Origin": "https://" + ADMIN, "X-Situate-CSRF": "1", "Content-Type": "application/json"}
SENDER = "sync@example.test"
DEPENDENCIES = {"postgres": "postgres:17-alpine", "gateway": "caddy",
                "mailpit": r"axllent/mailpit:v[0-9]+\.[0-9]+\.[0-9]+"}
UP = ["up", "--wait", "--wait-timeout", "90", "--force-recreate", "--pull", "never", "--no-build"]
COMPOSE = {
    "template": ["config", "--format", "json", "--no-interpolate"],
    "render": ["config", "--format", "json"],
    "stop": ["stop", "gateway", "backend"],
    "dependencies": ["up", "--wait", "--wait-timeout", "90", "--pull", "never", "--no-build",
                     "postgres", "mailpit", "edge"],
    "socket-mode": ["exec", "-T", "gateway", "stat", "-c", "%u:%a", "/run/sync/api.sock"],
    "edge-port": ["port", "edge", "9443"],
    "edge-ca": ["exec", "-T", "edge", "cat", "/data/caddy/pki/authorities/local/root.crt"],
    "start": [*UP, "--no-deps", "backend", "gateway"],
    "backend-id": ["ps", "--quiet", "--no-trunc", "backend"],
    "join": [*UP, "--no-deps", "candidate"],
    "candidate-id": ["ps", "--quiet", "--no-trunc", "candidate"],
    "candidate-port": ["port", "gateway", "9444"],
    "end-streams": ["kill", "--signal", "USR1", "backend"],
    "end-candidate-streams": ["kill", "--signal", "USR1", "candidate"],
    "withdraw": ["stop", "--timeout", "25", "backend"],
    "return": ["start", "backend"],
    "withdraw-candidate": ["stop", "--timeout", "25", "candidate"],
    "drained": ["ps", "--all", "--status", "exited", "--format", "{{.ExitCode}}", "backend"],
    "postgres-id": ["ps", "--quiet", "--no-trunc", "postgres"],
    "port": ["port", "gateway", "9443"],
    "ca": ["exec", "-T", "gateway", "cat", "/data/caddy/pki/authorities/local/root.crt"],
    "down": ["down", "--volumes", "--timeout", "10"],
}


def require(condition, message):
    if not condition:
        raise RuntimeError(message)


def sign_in_code(text):
    codes = [line for line in text.splitlines() if re.fullmatch(r"[0-9]{6}", line)]
    require(len(codes) == 1, "Expected one six-digit code.")
    return codes[0]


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
        "trusted_peer": GATEWAY_IP, "allowed_emails": "all",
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
    image, = re.findall(rf"^\s*image: ({DEPENDENCIES['mailpit']}@{DIGEST})$", local, re.M)
    return {
        "image": image, "pull_policy": "never", "networks": ["smtp"],
        "command": ["--smtp-require-tls", "--smtp-tls-cert", "/smtp.pem",
                    "--smtp-tls-key", "/smtp.key", "--smtp-auth-file", "/auth"],
        "volumes": [f"{directory / name}:/{name}:ro" for name in ("auth", "smtp.key", "smtp.pem")],
    }


def public_edge(directory, image, routes, portal):
    # Exercise the production handlers on loopback with a disposable trust anchor.
    for host in ((SYNC, ADMIN) if portal else (SYNC,)):
        site = f"https://{host} {{"
        require(routes.count(site) == 1, "Missing public HTTPS site.")
        environment = "\n header X-Situate-Environment test" if host == ADMIN else ""
        routes = routes.replace(site, f"https://{host}:9443 {{\n tls internal{environment}")
    edge = directory / "edge.caddy"
    edge.write_text("{\n admin off\n auto_https disable_redirects\n skip_install_trust\n"
                    "}\n" + routes)
    edge.chmod(0o644)
    return {
        "image": image, "pull_policy": "never", "ports": ["127.0.0.1::9443"],
        "volumes": ["./edge.caddy:/etc/caddy/Caddyfile:ro", "socket:/run/sync:ro", "edge-tls:/data"],
    }


class LoopbackHTTPS(HTTPSConnection):
    def __init__(self, host, port, context, timeout):
        super().__init__(host, context=context, timeout=timeout)
        self.loopback_port = port

    def connect(self):
        with socket.create_connection(("127.0.0.1", self.loopback_port), self.timeout) as raw:
            self.sock = self._context.wrap_socket(raw, server_hostname=self.host)


class Stack:
    def __init__(self, directory, image):
        scope = runtime.ingress_scope()
        require(scope in (runtime.SYNC_SCOPE, runtime.ADMIN_SCOPE), "Unreviewed hosted ingress configuration.")
        self.portal = scope == runtime.ADMIN_SCOPE
        self.directory = directory
        self.project = "hosted-smoke-" + secrets.token_hex(12)
        self.image = image
        self.public = False
        self.env = {"PATH": os.environ["PATH"], "HOME": str(directory),
                    **{name: secrets.token_hex(32) for name in ("CODE_KEY", "DB_PASSWORD", "PROBE_KEY")}}
        self.file = directory / "compose.yaml"

    def docker(self, action, value=None):
        if action == "image":
            require(matches(value, DIGEST), "Expected a full local image ID.")
            args = ["image", "inspect", "--format", "{{.Os}}:{{.Id}}", "--", value]
        elif action in DEPENDENCIES:
            require(matches(value, DEPENDENCIES[action] + "@" + DIGEST), "Unexpected dependency image.")
            args = ["image", "inspect", "--format", "{{.Id}}", "--", value]
        elif action == "container":
            require(matches(value, HEX_256), "Expected one backend container ID.")
            args = ["inspect", "--format", "{{.Image}}", "--", value]
        elif action == "volumes":
            args = ["volume", "ls", "--quiet", "--filter", f"name={self.project}"]
        else:
            if action == "inbox":
                require(matches(value, r"messages|message/[A-Za-z0-9_-]+"), "Invalid Mailpit path.")
                command = ["exec", "-T", "mailpit", "wget", "-qO-", "http://127.0.0.1:8025/api/v1/" + value]
            else:
                require(action in COMPOSE, "Unsupported smoke command.")
                command = COMPOSE[action]
            args = ["compose", "--env-file", "/dev/null", "-p", self.project, "-f", str(self.file), *command]
        result = subprocess.run(["docker", "--host", "unix:///var/run/docker.sock", *args],
                                cwd=self.directory, env=self.env, stdin=subprocess.DEVNULL,
                                capture_output=True, text=True, timeout=180, check=True)
        return result.stdout.strip()

    def configure(self):
        identity = self.docker("image", self.image)
        require(identity == "linux:" + self.image, "Expected the tested local Linux image.")
        fixtures(self.directory)
        self.file.write_bytes((HOST / "compose.yaml").read_bytes())
        config = json.loads(self.docker("template"))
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
                              f"{self.directory}/gate:/gate:ro", "socket:/run/sync"]
        config["volumes"] = {"pgdata": {}, "tls": {}, "socket": {}, "edge-tls": {}}
        services["edge"] = public_edge(self.directory, gateway["image"], (HOST / "sync.caddy").read_text(), self.portal)
        config["networks"]["smtp"]["internal"] = True
        services["mailpit"] = mailpit(self.directory)
        for name in DEPENDENCIES:
            self.docker(name, services[name]["image"])
        self.file.write_text(json.dumps(config))
        rendered = json.loads(self.docker("render"))
        for name, address in (("gateway", GATEWAY_IP), ("backend", BACKEND_IP)):
            require(rendered["services"][name]["networks"]["ingress"]["ipv4_address"] == address,
                    "Unexpected ingress route.")
        for name in ("database", "ingress", "smtp"):
            require(rendered["networks"][name].get("internal"), "Expected isolated service networks.")
        existing = self.docker("volumes")
        require(not existing, "Disposable project volumes already exist.")

    def replace(self, image, admin_email=None):
        identity = self.docker("image", image)
        require(identity == "linux:" + image, "Expected the reviewed local Linux image.")
        (self.directory / "gate/public").unlink()
        self.request("/v1/sync/events", expected=503)
        if self.portal:
            self.request("/", host=ADMIN, expected=503)
        (self.directory / "gate/admitted").unlink()
        config = json.loads(self.file.read_text())
        config["services"]["backend"]["image"] = image
        self.file.write_text(json.dumps(config))
        self.image = image
        before = self.store
        self.start(initialize=False, admin_email=admin_email)
        require(self.store == before, "Replacement changed the database identity, namespace or format.")
        self.admit()

    def start(self, initialize, admin_email=None):
        require(self.portal or admin_email is None, "Admin settings require the reviewed portal routes.")
        self.public = False
        if not initialize:
            self.docker("stop")
            hosted = self.directory / "hosted.json"
            settings = json.loads(hosted.read_text())
            settings.pop("admin_email", None)
            if admin_email:
                settings["admin_email"] = admin_email
            replacement = self.directory / "next.json"
            replacement.write_text(json.dumps(settings))
            replacement.chmod(0o444)
            replacement.replace(hosted)
        self.admin_email = admin_email
        self.env["INITIALIZE"] = "--initialize" if initialize else ""
        self.docker("dependencies")
        self.docker("start")
        cid = self.docker("backend-id")
        require(self.docker("container", cid) == self.image,
                "Compose started a different backend image.")
        address = self.docker("port")
        require(re.fullmatch(r"127\.0\.0\.1:[0-9]+", address), "Expected a loopback gateway.")
        self.port = int(address.split(":")[1])
        self.ready()
        pg = self.docker("postgres-id")
        require(matches(pg, HEX_256), "Expected one PostgreSQL container ID.")
        self.store = database_info(pg, ROOT / "services/backend/src/catalog.sql")
        return self.store["namespace"]

    def ready(self):
        for _ in range(45):
            try:
                ca = self.docker("ca")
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

    def connection(self, timeout=10, host=SYNC):
        if self.public:
            return LoopbackHTTPS(host, self.port, self.context, timeout)
        return HTTPSConnection("127.0.0.1", self.port, context=self.context, timeout=timeout)

    def request(self, path, body=None, headers=None, expected=200, *, host=SYNC, response_headers=None):
        with closing(self.connection(host=host)) as connection:
            connection.request("GET" if body is None else "POST", path, body, headers or {})
            response = connection.getresponse()
            require(response.status == expected, f"{path}: expected HTTP {expected}, got {response.status}.")
            if response_headers is not None:
                response_headers.update(response.headers)
            return response.read()

    def account(self, route, payload, expected=200):
        body = self.request("/v1/account/" + route, json.dumps(payload),
                            {"Content-Type": "application/json"}, expected)
        if expected == 200:
            return json.loads(body)

    def inbox(self, path):
        return json.loads(self.docker("inbox", path))

    def admit(self):
        self.account("email-code", {"email": EMAIL}, 403)
        (self.directory / "gate/admitted").touch()
        self.request("/readyz")
        self.request("/healthz", expected=403)
        spoofed = {"X-Situate-Admin": "1", "X-Situate-Source": "invalid", "X-Forwarded-Host": ADMIN}
        self.request("/", headers=spoofed, expected=403)
        self.request("/api/session", "{}", {**ADMIN_HEADERS, **spoofed}, 403)
        require(self.docker("socket-mode") == "0:600", "Unexpected public socket permissions.")
        address = self.docker("edge-port")
        require(re.fullmatch(r"127\.0\.0\.1:[0-9]+", address), "Expected a loopback test edge.")
        self.port = int(address.split(":")[1])
        self.context = ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT)
        self.context.load_verify_locations(cadata=self.docker("edge-ca"))
        self.public = True
        if self.portal:
            self.request("/", host=ADMIN, expected=503)
            self.request("/api/session", "{}", ADMIN_HEADERS, 503, host=ADMIN)
        self.account("email-code", {"email": EMAIL}, 503)
        self.request("/v1/account/diagnostic-reports", expected=503)
        (self.directory / "gate/public").touch()
        for path in ("/healthz", "/readyz", "/v1/local/mail"):
            self.request(path, headers={"X-Situate-Probe": self.env["PROBE_KEY"]}, expected=404)
        self.request("/v1/sync/events", headers=spoofed if self.portal else {}, expected=401)
        self.request("/", headers=spoofed, expected=404)
        self.request("/api/session", "{}", {**ADMIN_HEADERS, **spoofed}, 404)
        if self.portal:
            self.check_admin_routes(spoofed)
        else:
            with closing(self.connection(host=ADMIN)) as connection:
                try:
                    connection.connect()
                except ssl.SSLError as error:
                    # Caddy rejects an unknown SNI before presenting a certificate.
                    if getattr(error, "reason", None) not in ("TLSV1_ALERT_INTERNAL_ERROR", "TLSV1_UNRECOGNIZED_NAME"):
                        raise
                else:
                    raise RuntimeError("Unexpected admin TLS site on sync-only ingress.")
        for _ in range(2):
            self.account("email-code", {"email": "invalid"}, 403)

    def check_admin_routes(self, spoofed):
        for path in ("/readyz", "/healthz", "/v1/sync/events", "/v1/account/email-code",
                     "/assets/main.js.map", "/assets/sub/main.js", "/api/session"):
            self.request(path, host=ADMIN, headers=spoofed, expected=404)
        self.request("/v1/account/email-code", "{}", ADMIN_HEADERS, 404, host=ADMIN)
        if not self.admin_email:
            self.request("/", host=ADMIN, expected=404)
            self.request("/api/session", "{}", ADMIN_HEADERS, 404, host=ADMIN)

    def diagnostic_report(self):
        self.request("/v1/account/diagnostic-reports", expected=405)
        report_id = str(uuid.uuid4())
        self.account("diagnostic-reports", {
            "id": report_id,
            "description": "Empty view",
            "details": {"appVersion": "1.0.0", "platform": "macos", "platformVersion": "26.0",
                        "architecture": "aarch64", "events": [], "incidents": []},
        }, 204)
        return report_id

    def mail_code(self, email):
        for _ in range(10):
            messages = [message for message in self.inbox("messages")["messages"]
                        if [to["Address"] for to in message["To"]] == [email]]
            if messages:
                break
            time.sleep(0.5)
        require(len(messages) == 1, "Expected one sign-in message in Mailpit.")
        message = messages[0]
        require(message["From"]["Address"] == SENDER, "Unexpected sign-in mail envelope.")
        return sign_in_code(self.inbox("message/" + message["ID"])["Text"])

    def sign_in(self):
        self.admit()
        require(self.inbox("messages")["total"] == 0, "A denied request sent mail.")
        challenge = self.account("email-code", {"email": EMAIL})["challengeId"]
        code = self.mail_code(EMAIL)
        device = {"deviceCredential": secrets.token_hex(32), "hostname": "smoke.test"}
        verified = self.account("verify-code", {**device, "email": EMAIL, "challengeId": challenge, "code": code})
        require(verified["kind"] == "creationRequired", "Expected a new account.")
        bearer = self.account("confirm-creation", {**device, "ticket": verified["ticket"]})["bearer"]
        require(matches(bearer, HEX_256), "Unexpected session credential.")
        return {"Authorization": "Bearer " + bearer}

    def admin(self, route, payload=None, *, cookie=None, expected=200, response_headers=None):
        headers = {**ADMIN_HEADERS, "X-Situate-Admin": "spoofed", "X-Situate-Source": "invalid"}
        if cookie:
            headers["Cookie"] = cookie
        body = self.request("/api/" + route, json.dumps(payload or {}), headers, expected,
                            host=ADMIN, response_headers=response_headers)
        if expected == 200:
            return json.loads(body)

    def admin_portal(self, report_id, sync_session):
        headers = {}
        page = self.request("/", host=ADMIN, response_headers=headers).decode()
        policy = headers.get("Content-Security-Policy", "").split("; ")
        require({"default-src 'none'", "script-src 'self'", "connect-src 'self'", "frame-ancestors 'none'"}
                .issubset(policy) and headers.get("Cache-Control") == "no-store"
                and headers.get("Strict-Transport-Security") == "max-age=31536000"
                and headers.get("Referrer-Policy") == "no-referrer", "Missing admin browser protections.")
        assets = re.findall(r'(?:src|href)="(/assets/[^"]+)"', page)
        require(any(asset.endswith(".js") for asset in assets), "Missing admin application script.")
        for asset in assets:
            require(self.request(asset, host=ADMIN), "Empty admin asset.")
        require(self.request("/assets/licenses.txt", host=ADMIN), "Missing license notice.")
        self.request("/assets/other.txt", host=ADMIN, expected=404)
        session_headers = {}
        self.admin("session", expected=401, response_headers=session_headers)
        require(session_headers.get("X-Situate-Environment") == "test", "Missing test environment on admin session.")
        for route in ("reports", "report", "accounts", "account"):
            self.admin(route, expected=401)
        self.request("/api/accounts", "{}", {**ADMIN_HEADERS, **sync_session}, 401, host=ADMIN)
        unknown = self.admin("code", {"email": EMAIL})
        require(unknown["challengeId"], "Missing challenge for an unlisted address.")
        require(self.inbox("messages")["total"] == 1, "An unauthorized request sent mail.")

        customer = "other@example.test"
        sync = self.account("email-code", {"email": customer})
        self.admin("verify", {**sync, "code": self.mail_code(customer)}, expected=401)
        challenge = self.admin("code", {"email": self.admin_email})
        credentials = {**challenge, "code": self.mail_code(self.admin_email)}
        self.account("verify-code", {**credentials, "email": self.admin_email,
                                     "deviceCredential": secrets.token_hex(32), "hostname": "smoke.test"}, 403)
        headers = {}
        verified = self.admin("verify", credentials, response_headers=headers)
        self.admin("verify", credentials, expected=401)
        require(verified["expiresIn"] > 0, "Expired admin login.")
        cookies = SimpleCookie(headers.get("Set-Cookie", ""))
        require(len(cookies) == 1, "Expected one admin cookie.")
        token, = cookies.values()
        require(token.key.startswith("__Host-") and token["secure"] and token["httponly"]
                and token["samesite"].lower() == "strict" and token["path"] == "/" and not token["domain"],
                "Unexpected admin cookie scope.")
        cookie = token.key + "=" + token.coded_value
        self.request("/v1/sync/events", headers={"Authorization": "Bearer " + token.value}, expected=401)
        require(self.admin("session", cookie=cookie)["expiresIn"] > 0, "Missing admin session.")
        self.request("/api/session", "{}", {**ADMIN_HEADERS, "Cookie": cookie, "X-Situate-Admin": "1"}, 404)
        self.admin_data(cookie, report_id)
        active = self.admin("session", {"action": "createToken"}, cookie=cookie)["created"]
        bearer = {**ADMIN_HEADERS, "Authorization": "Bearer " + active["secret"]}
        self.admin("logout", cookie=cookie, expected=204)
        for route in ("session", "reports", "accounts"):
            self.admin(route, cookie=cookie, expected=401)
        self.request("/api/reports", "{}", bearer, host=ADMIN)
        return bearer

    def admin_data(self, cookie, report_id):
        reports = self.admin("reports", cookie=cookie)
        report, = reports["items"]
        require(report["id"] == report_id and report["platform"] == "macos"
                and report["appVersion"] == "1.0.0" and reports["next"] is None, "Unexpected report list.")
        detail = self.admin("report", {"id": report_id}, cookie=cookie)
        require(detail["id"] == report_id and detail["description"] == "Empty view"
                and detail["receivedAt"] == report["receivedAt"]
                and detail["details"]["platformVersion"] == "26.0", "Unexpected report details.")

        created = self.admin("session", {"action": "createToken"}, cookie=cookie)
        token = created["created"]["secret"]
        keys = self.admin("session", {"action": "listTokens"}, cookie=cookie)
        require(keys == {"tokens": created["tokens"]}, "Token list exposed unexpected fields.")
        key, = keys["tokens"]
        require(key["id"] == created["created"]["id"], "Created token ID differs from the list.")
        auth_headers = {**ADMIN_HEADERS, "Authorization": "Bearer " + token}
        page = self.request("/api/reports", '{"after":null}', auth_headers, host=ADMIN)
        require(json.loads(page) == reports, "Report list differs between bearer and session access.")
        result = self.request("/api/report", json.dumps({"id": report_id}), auth_headers, host=ADMIN)
        require(json.loads(result) == detail, "Report details differ between bearer and session access.")
        self.request("/api/accounts", "{}", auth_headers, 401, host=ADMIN)
        self.request("/api/session", '{"action":"createToken"}', auth_headers, 401, host=ADMIN)
        revoked = self.admin("session", {"action": "revokeToken", "id": key["id"]}, cookie=cookie)
        require(revoked == {"tokens": []}, "Token revocation failed.")
        self.request("/api/reports", "{}", auth_headers, 401, host=ADMIN)

        accounts = self.admin("accounts", cookie=cookie)
        account, = accounts["items"]
        require(account["maskedEmail"] and EMAIL not in account["maskedEmail"] and accounts["next"] is None,
                "Unexpected account list.")
        for query in (EMAIL, account["id"]):
            result = self.admin("account", {"query": query}, cookie=cookie)
            require(result["id"] == account["id"] and result["email"] == EMAIL
                    and result["devices"] == result["sessions"] == 1 and result["limitBytes"] > 0
                    and result["activeCopies"] == result["usedBytes"] == result["stagedBytes"] == 0,
                    "Unexpected support account details.")

    def source_budget(self):
        # Both malformed requests and the three sign-in calls spend source attempts.
        for index in range(6, 62):
            source = f"192.0.2.{index}"
            self.request("/v1/account/sessions", b"",
                         {"X-Situate-Source": source, "X-Forwarded-For": source},
                         expected=401 if index <= 60 else 429)

    def identity(self, namespace, session):
        envelope = bytes.fromhex("8401835820" + namespace + "f6f61834")
        reply = self.request("/v1/sync/records", envelope + b"\x80",
                             {**session, "Content-Type": "application/vnd.situate.sync+cbor"})
        require(len(reply) == 76 and reply.startswith(envelope + b"\x82\x50") and reply[59] == 0x50,
                "Invalid session identity record.")
        return reply

    def configure_overlap(self, image):
        config = json.loads(self.file.read_text())
        services = config["services"]
        services["backend"]["environment"]["SITUATE_SYNC_OVERLAP"] = "v1"
        candidate = deepcopy(services["backend"])
        candidate["image"] = image
        candidate_ip = str(runtime.INGRESS[4])
        candidate["networks"]["ingress"]["ipv4_address"] = candidate_ip
        services["candidate"] = candidate
        services["gateway"]["ports"].append("127.0.0.1::9444")
        with (self.directory / "Caddyfile").open("a") as out:
            out.write("""
https://127.0.0.1:9444 {
    tls internal
    @exchange path /v1/sync/records /v1/account/email-code /v1/account/confirm-creation /v1/account/sign-out
    handle @exchange {
        reverse_proxy %s:8080 {
            header_up X-Situate-Source {remote_host}
        }
    }
    handle {
        respond 404
    }
}
""" % candidate_ip)
        self.file.write_text(json.dumps(config))

    def overlap(self, image, namespace, session, expected):
        self.configure_overlap(image)
        self.replace(self.image)
        other = copy(self)
        other.public = False
        other.context = ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT)
        other.context.load_verify_locations(cadata=self.docker("ca"))
        address = self.docker("candidate-port")
        require(re.fullmatch(r"127\.0\.0\.1:[0-9]+", address), "Expected a loopback candidate.")
        other.port = int(address.split(":")[1])

        def check(stack):
            require(stack.identity(namespace, session) == expected, "Identity changed during overlap.")

        def during(action, serving):
            with ThreadPoolExecutor(max_workers=1) as pool:
                change = pool.submit(self.docker, action)
                check(serving)
                while not change.done():
                    time.sleep(0.1)
                    check(serving)
                change.result()

        def wait_for(joining, serving):
            for attempt in range(45):
                try:
                    check(joining)
                    return
                except (OSError, HTTPException, RuntimeError):
                    if attempt == 44:
                        raise
                    check(serving)
                    time.sleep(1)

        with closing(self.connection(timeout=10)) as connection:
            connection.request("GET", "/v1/sync/events", headers=session)
            stream = connection.getresponse()
            require(stream.status == 200 and stream.read(len(READY_FRAME)) == READY_FRAME, "Expected open event stream.")
            during("join", self)
            require(self.docker("container", self.docker("candidate-id")) == image, "Wrong overlap image.")
            wait_for(other, self)
            email = "pair@example.test"
            challenge = other.account("email-code", {"email": email})
            device = {"deviceCredential": secrets.token_hex(32), "hostname": "overlap.test"}
            verified = self.account("verify-code", {**device, **challenge, "email": email, "code": self.mail_code(email)})
            require(verified["kind"] == "creationRequired", "Previous image could not verify the new challenge.")
            created = other.account("confirm-creation", {**device, "ticket": verified["ticket"]})
            second = {"Authorization": "Bearer " + created["bearer"]}
            require(self.identity(namespace, second) == other.identity(namespace, second),
                    "The two images disagree about a new device.")
            self.docker("end-streams")
            # Read through any queued heartbeats to EOF under the socket deadline.
            stream.read()
            check(self)
            during("withdraw", other)
            require(self.docker("drained") == "0", "Previous backend failed to drain.")
            check(other)

        other.request("/v1/account/sign-out", b"", second, 204)
        during("return", other)
        wait_for(self, other)
        self.request("/v1/account/sessions", b"", second, 401)
        self.docker("end-candidate-streams")
        check(other)
        during("withdraw-candidate", self)
        check(self)
        self.request("/v1/account/sessions", b"", second, 401)

    def events(self, session):
        with closing(self.connection(timeout=30)) as connection:
            connection.request("GET", "/v1/sync/events", headers=session)
            response = connection.getresponse()
            require(response.status == 200 and response.headers.get_content_type() == "text/event-stream",
                    "Expected an authenticated event stream.")
            for frame in (READY_FRAME, b": keep-alive\n\n"):
                require(response.read(len(frame)) == frame, "Missing ready event or heartbeat.")


def check_browser(stack, admin_email):
    with closing(stack.connection(host=ADMIN)) as connection:
        connection.connect()
        certificate = connection.sock.getpeercert(binary_form=True)
    config = {"port": stack.port, "certificate": base64.b64encode(certificate).decode(),
              "admin": admin_email, "owner": EMAIL}
    env = {name: os.environ[name] for name in ("PATH", "HOME", "VOLTA_HOME", "PLAYWRIGHT_BROWSERS_PATH")
           if name in os.environ}
    driver = Path(__file__).with_name("hosted_browser.mjs")
    with subprocess.Popen(["node", str(driver)], cwd=ROOT, env=env, text=True,
                          stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL) as browser:
        try:
            browser.stdin.write(json.dumps(config) + "\n")
            browser.stdin.flush()
            ready, _, _ = select.select([browser.stdout], [], [], 45)
            require(ready and browser.stdout.readline() == "code\n",
                    "Browser sign-in failed before code entry. Check client Playwright and Chromium.")
            output, _ = browser.communicate(stack.mail_code(admin_email) + "\n", timeout=90)
            if browser.returncode != 0 or output != "passed\n":
                stage = output.strip()
                if stage not in ("login", "reports", "tokens", "accounts", "logout"):
                    stage = "unknown"
                raise RuntimeError(f"Admin browser journey failed at stage: {stage}.")
        finally:
            if browser.poll() is None:
                browser.kill()


def main(browser_check=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("image", help="local sha256:<64 lowercase hex digits> image ID")
    parser.add_argument("--previous", help="initialize with the previous image and rehearse rollback")
    parser.add_argument("--browser", action="store_true", help="exercise the hosted admin UI in local Chromium")
    args = parser.parse_args()
    if args.browser:
        browser_check = check_browser
    images = [args.image] if args.previous is None else [args.image, args.previous]
    if len(set(images)) != len(images) or not all(matches(image, DIGEST) for image in images):
        parser.error("Expected distinct full local image IDs.")
    signal.signal(signal.SIGTERM, terminate)
    with tempfile.TemporaryDirectory() as directory:
        stack = Stack(Path(directory), images[-1])
        if browser_check and not stack.portal:
            parser.error("--browser requires the reviewed admin portal routes.")
        stack.configure()
        try:
            namespace = stack.start(initialize=True)
            session = stack.sign_in()
            stack.source_budget()
            identity = stack.identity(namespace, session)
            if args.previous:
                stack.replace(args.image)
            if stack.portal:
                stack.replace(args.image, ADMIN_EMAIL)
            report_id = stack.diagnostic_report()
            if stack.portal:
                report_headers = stack.admin_portal(report_id, session)
            require(stack.identity(namespace, session) == identity, "Replacement changed the session identity.")
            stack.events(session)
            if args.previous:
                if stack.portal:
                    stack.replace(args.image)
                stack.replace(args.previous)
                require(stack.identity(namespace, session) == identity, "Rollback changed the session identity.")
                stack.events(session)
                if os.environ.get("VERIFY_OVERLAP") == "true":
                    stack.overlap(args.image, namespace, session, identity)
                if stack.portal:
                    stack.replace(args.image, ADMIN_EMAIL)
                    stack.request("/api/reports", "{}", report_headers, 401, host=ADMIN)
            if browser_check:
                stack.replace(args.image, "browser@example.test")
                browser_check(stack, stack.admin_email)
        finally:
            stack.docker("down")
    scope = "admin portal" if stack.portal else "admin exclusion"
    print(f"Hosted admission, {scope}, TLS mail, session persistence, records and event stream passed.")
    print(json.dumps({key: stack.store[key] for key in ("postgres_version_num", "schema", "catalog_fingerprint")}))


def terminate(signum, _frame):
    raise SystemExit(128 + signum)


if __name__ == "__main__":
    main()
