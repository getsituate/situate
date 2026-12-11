import hashlib
import json
import os
import secrets
import shutil
import ssl
import stat
import subprocess
import unittest
from dataclasses import dataclass
from http.server import BaseHTTPRequestHandler, HTTPServer
from pathlib import Path
from tempfile import TemporaryDirectory
from threading import Thread


SMOKE = Path(__file__).resolve().parents[1] / "docker-smoke.sh"
COPIES = "/v1/copies"
COPY_ID = "copy+fixture"
COPY = f"{COPIES}/copy%2Bfixture"
MANIFEST = bytes([0, 255, 1, 10])
PAYLOAD_A = bytes([2, 0, 128])
PAYLOAD_B = bytes([3, 254, 0, 10, 4])
CREATION = {"creationId": "smoke-creation", "recoveryRecordHex": "00adff"}
PUBLICATION = {
    "expectedHead": None,
    "manifest": "manifest",
    "payloads": ["payload-b", "payload-a"],
}
COMMITTED = {"kind": "committed", "revision": "revision-fixture"}
MISSING = {"kind": "rejected", "reason": "missingMaterial"}
STALE = {"kind": "rejected", "reason": "staleHead"}


@dataclass(frozen=True)
class Step:
    method: str
    path: str
    status: int
    output: object = None
    body: object = None
    upload_digest: str = ""
    unit_metadata: bytes = b""
    other: bool = False


def upload(unit, status, body, digest_of=None):
    return Step(
        "PUT", f"{COPY}/units/{unit}", status, body=body,
        upload_digest=hashlib.sha256(digest_of or body).hexdigest(),
    )


def download(unit, body, corrupt=False):
    return Step(
        "GET", f"{COPY}/units/{unit}", 200,
        bytes(len(body)) if corrupt else body, unit_metadata=body,
    )


def publish(operation, output, body=PUBLICATION, status=200, other=False):
    return Step("PUT", f"{COPY}/publications/{operation}", status, output, body, other=other)


def run_flow(test, before, after):
    steps = iter(before + after)
    observed = 0
    errors = []
    owner, other = (secrets.token_hex(32) for _ in range(2))
    with TemporaryDirectory(prefix="sync-workspace-smoke-") as work:
        work_dir = Path(work)
        restarted = work_dir / "restarted"
        subprocess.run([
            "bash", "-c", 'source "$1"; umask 077; make_tls_authority "$2"',
            "workspace-fixture", SMOKE, work_dir / "tls",
        ], check=True, timeout=10)
        curl = shutil.which("curl")
        test.assertIsNotNone(curl, "curl is required for the fixture")
        curl_guard = work_dir / "curl"
        curl_guard.write_text('''#!/usr/bin/env bash
set -euo pipefail
work_dir="${BASH_SOURCE[0]%/*}"
IFS= read -r owner < "$work_dir/owner.header"
IFS= read -r other < "$work_dir/other.header"
for argument in "$@"; do
  case "$argument" in
    *"${owner##* }"*|*"${other##* }"*)
      printf '%s\\n' 'curl argument exposed an account token' >&2
      exit 1 ;;
  esac
done
exec "$WORKSPACE_FIXTURE_CURL" "$@"
''')
        curl_guard.chmod(0o700)

        class Handler(BaseHTTPRequestHandler):
            def log_message(self, *_):
                pass

            def handle_request(self):
                nonlocal observed
                try:
                    step = next(steps)
                    test.assertEqual((self.command, self.path), (step.method, step.path))
                    test.assertTrue(
                        self.headers.get("Authorization") == f"Bearer {other if step.other else owner}",
                        "Expected a bearer for the correct account",
                    )
                    test.assertEqual(restarted.exists(), observed >= len(before))
                    observed += 1
                    body = self.rfile.read(int(self.headers.get("Content-Length", 0)))
                    if step.upload_digest:
                        test.assertEqual(self.headers.get("Content-Type"), "application/octet-stream")
                        test.assertEqual(self.headers.get("X-Situate-Sha256"), step.upload_digest)
                        test.assertEqual(body, step.body)
                    elif step.body is not None:
                        test.assertEqual(self.headers.get("Content-Type"), "application/json")
                        test.assertEqual(json.loads(body), step.body)
                    else:
                        test.assertEqual(body, b"")
                except Exception as error:
                    errors.append(error)
                    self.send_error(500)
                    return
                self.send_response(step.status)
                self.send_header("Cache-Control", "no-store")
                if step.unit_metadata:
                    self.send_header("X-Situate-Sha256", hashlib.sha256(step.unit_metadata).hexdigest())
                    self.send_header("X-Situate-Unit-Length", str(len(step.unit_metadata)))
                output = step.output
                if isinstance(output, bytes):
                    self.send_header("Content-Type", "application/octet-stream")
                elif output is not None:
                    self.send_header("Content-Type", "application/json")
                    output = json.dumps(output).encode()
                self.end_headers()
                if output:
                    self.wfile.write(output)

            do_GET = do_HEAD = do_POST = do_PUT = handle_request

        with HTTPServer(("127.0.0.1", 0), Handler) as server:
            tls = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
            tls.load_cert_chain(work_dir / "tls/tls.crt", work_dir / "tls/tls.key")
            server.socket = tls.wrap_socket(server.socket, server_side=True)
            thread = Thread(target=server.serve_forever)
            thread.start()
            try:
                result = subprocess.run([
                    "bash", "-c", '''
                    source "$1"
                    work_dir="$2"
                    response="$work_dir/response"
                    api_url="$3"
                    SYNC_STACK_TLS_DIR="$work_dir/tls"
                    umask 077
                    for account in owner other; do
                      IFS= read -r account_response
                      printf '%s\\n' "$account_response" > "$response"
                      save_session_header "$work_dir/$account.header"
                    done
                    age_abandoned_unit() { :; }
                    recreate_postgres() { touch "$work_dir/replaced"; }
                    make_tls_authority() { :; }
                    start_backend() {
                      SYNC_STACK_TLS_DIR="$work_dir/tls"
                      mv "$work_dir/replaced" "$work_dir/restarted"
                    }
                    require_untrusted() { :; }
                    workspace_round_trip "$work_dir/owner.header" "$work_dir/other.header"
                    ''',
                    "workspace-fixture", SMOKE, work, f"https://127.0.0.1:{server.server_port}",
                ],
                    input="".join(json.dumps({"bearer": token}) + "\n" for token in (owner, other)),
                    capture_output=True, text=True, timeout=10,
                    env={**os.environ, "PATH": work + os.pathsep + os.environ["PATH"],
                         "WORKSPACE_FIXTURE_CURL": str(Path(curl).resolve())},
                )
            except subprocess.TimeoutExpired:
                test.fail("Workspace smoke fixture timed out.")
            finally:
                server.shutdown()
                thread.join()
        for account in ("owner", "other"):
            test.assertEqual(stat.S_IMODE((work_dir / f"{account}.header").stat().st_mode), 0o600)
    output = result.stdout + result.stderr
    test.assertTrue(owner not in output and other not in output, "Output exposed an account token")
    if errors:
        raise errors[0]
    test.assertEqual(observed, len(before) + len(after), output)
    return result.returncode, output


class WorkspaceSmokeTest(unittest.TestCase):
    def test_workspace_flow(self):
        create = Step("POST", COPIES, 200, {"copyId": COPY_ID}, CREATION)
        empty = Step("GET", COPIES, 200, {"copies": []})
        discover = Step("GET", COPIES, 200, {"copies": [COPY_ID]})
        head = f"{COPY}/head"
        unpublished = Step("GET", head, 200, {"head": None})
        manifest = f"{COPY}/units/manifest"
        first = f"{COPY}/publications/first"
        incomplete = f"{COPY}/publications/incomplete"
        stale = f"{COPY}/publications/stale"
        sign_out = "/v1/account/sign-out-all"
        published = Step("GET", head, 200, {"head": {
            "revision": COMMITTED["revision"], "manifest": "manifest", "payloads": ["payload-b", "payload-a"],
        }})
        before = [
            create, create, unpublished, empty,
            upload("manifest", 400, MANIFEST, PAYLOAD_A), Step("HEAD", manifest, 404),
            upload("manifest", 204, MANIFEST), upload("manifest", 204, MANIFEST),
            upload("manifest", 409, PAYLOAD_A), Step("HEAD", manifest, 200, unit_metadata=MANIFEST),
            Step("GET", manifest, 404), upload("payload-a", 204, PAYLOAD_A),
            Step("GET", first, 200, {"kind": "notRecorded"}), publish("incomplete", MISSING),
            upload("payload-b", 204, PAYLOAD_B), publish("incomplete", MISSING),
            unpublished, empty, publish("first", COMMITTED), discover,
            upload("abandoned", 204, PAYLOAD_A), upload("extra", 507, PAYLOAD_A),
        ]
        persisted = [
            Step("HEAD", f"{COPY}/units/abandoned", 404), upload("abandoned", 204, PAYLOAD_A),
            Step("GET", first, 200, COMMITTED), Step("GET", incomplete, 200, MISSING),
            published, discover,
        ]
        after = [
            *persisted, download("manifest", MANIFEST),
            download("payload-a", PAYLOAD_A), download("payload-b", PAYLOAD_B),
            publish("first", COMMITTED),
            publish("first", None, {**PUBLICATION, "payloads": ["payload-a", "payload-b"]}, status=409),
            publish("stale", STALE), Step("GET", stale, 200, STALE), published,
            Step("GET", COPIES, 200, {"copies": []}, other=True),
            Step("GET", manifest, 403, other=True), publish("stale", None, status=403, other=True),
            Step("POST", sign_out, 204), Step("GET", manifest, 401), Step("POST", sign_out, 401),
        ]
        status, output = run_flow(self, before, after)
        self.assertEqual(status, 0, output)
        status, output = run_flow(self, before, [*persisted, download("manifest", MANIFEST, corrupt=True)])
        self.assertEqual(status, 1, output)
        self.assertIn("Downloaded manifest does not match the uploaded bytes", output)

    def test_missing_workspace_routes_fail(self):
        status, output = run_flow(self, [Step("POST", COPIES, 404, body=CREATION)], [])
        self.assertEqual(status, 1, output)
        self.assertIn("POST /v1/copies: expected HTTP 200, got 404", output)


if __name__ == "__main__":
    unittest.main()
