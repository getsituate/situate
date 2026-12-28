"""Local observations for an exclusively locked, single-writer deployment."""

import base64
import hashlib
from http.client import HTTPException, HTTPSConnection
from ipaddress import IPv4Network
import json
import os
from pathlib import Path
import re
import ssl
import subprocess
import tempfile
import time

from preflight import DEPLOYED_IMAGE_REF, DIGEST, SOURCE_SHA, Refusal, image_digest, matches, parse_json, require, sha256


HERE = Path(__file__).resolve().parent
ROOT = Path("/srv/situate-backend")
PRIVATE = ROOT / "private"
GATE = Path("/run/situate-backend")
SOCKET = Path("/run/situate-sync/api.sock")
CA = ROOT / "tls/caddy/pki/authorities/local/root.crt"
PROJECT = "situate-backend"
INGRESS = IPv4Network("172.30.94.0/29")
GATEWAY_IP = str(INGRESS[2])
BACKEND_IP = str(INGRESS[3])
ENV = {"PATH": "/usr/local/bin:/usr/bin:/bin", "HOME": "/root"}
HEX = r"[0-9a-f]{64}"
SYNC_SCOPE = "sha256:e1cc541dbed806dd4d7defac4bbc68c92b0ae760ffc47094bc47cb1dadc4d354"
ADMIN_SCOPE = "sha256:087a87d3813a933c0ee8bb61dd7d4a19ae66f99ddd447e3b8eac450dedb333fd"


def run(*args, env=ENV, timeout=120):
    try:
        return subprocess.check_output(args, env=env, stdin=subprocess.DEVNULL,
                                       stderr=subprocess.DEVNULL, timeout=timeout).decode().strip()
    except (OSError, subprocess.SubprocessError):
        raise Refusal(f"{args[0]} operation failed; inspect the host before retrying.") from None


def write(path, data, mode=0o600, *, owner=None):
    file = tempfile.NamedTemporaryFile(dir=path.parent, delete=False)
    try:
        with file:
            file.write(data)
            file.flush()
            if owner is not None:
                os.fchown(file.fileno(), *owner)
            os.fchmod(file.fileno(), mode)
            os.fsync(file.fileno())
        os.replace(file.name, path)
    except Exception:
        Path(file.name).unlink(missing_ok=True)
        raise
    fd = os.open(path.parent, os.O_DIRECTORY)
    try:
        os.fsync(fd)
    finally:
        os.close(fd)


def volume_device(volume):
    require(matches(volume, r"[1-9][0-9]{0,14}"), "Invalid backend volume ID.")
    device = Path("/dev/disk/by-id/scsi-0HC_Volume_" + volume)
    require(device.is_block_device(), "Backend volume is not attached.")
    return device


def mounted(volume):
    major_minor = run("lsblk", "-dnro", "MAJ:MIN", volume_device(volume))
    require(re.fullmatch(r"[0-9]+:[0-9]+", major_minor)
            and run("findmnt", "-rn", "-M", ROOT, "-o", "MAJ:MIN,FSTYPE,FSROOT") == major_minor + " ext4 /"
            and run("findmnt", "-Rrn", "-M", ROOT, "-o", "TARGET") == str(ROOT)
            and {"rw", "nodev", "nosuid", "noexec"} <= set(
                run("findmnt", "-rn", "-M", ROOT, "-o", "OPTIONS").split(","))
            and run("stat", "-c", "%u:%a", ROOT) == "0:700",
            "Wrong or unsafe backend mount.")


def mount(volume):
    require(ROOT.is_dir() and not ROOT.is_symlink() and not any(ROOT.iterdir())
            and not os.path.ismount(ROOT), "Expected an empty, unmounted backend mountpoint.")
    run("mount", "-t", "ext4", "-o", "rw,nodev,nosuid,noexec", volume_device(volume), ROOT)
    mounted(volume)


def ingress_scope():
    return sha256(b"\0".join((HERE / name).read_bytes() for name in ("Caddyfile", "compose.yaml", "sync.caddy")))


def ingress_transition(approval, *, candidate=False):
    match = re.fullmatch(rf"admin-v1:({SOURCE_SHA}):({DIGEST}):({DIGEST})", approval)
    require(match, "Invalid backend ingress approval.")
    revision, source, destination = match.groups()
    require((source, destination) in ((SYNC_SCOPE, ADMIN_SCOPE), (ADMIN_SCOPE, SYNC_SCOPE))
            and ingress_scope() == (destination if candidate else source),
            "Backend ingress does not match the approved proxy change.")
    if candidate:
        provenance = (HERE.parent / "image-provenance").read_text().splitlines()
        require([line for line in provenance if line.startswith("source_revision=")] == ["source_revision=" + revision],
                "Unexpected replacement image revision.")
    return source, destination


def public_probe(expected):
    domain = "sync.getsituate.com"
    for path, code in (("/readyz", "404"), ("/v1/sync/events", expected)):
        status = run("curl", "-q", "--noproxy", "*", "-sS", "--max-time", "12",
                     "--resolve", domain + ":443:127.0.0.1", "-o", "/dev/null", "-w", "%{http_code}",
                     "https://" + domain + path)
        require(status == code, "Unexpected public sync response or certificate.")


def binding(volume):
    mounted(volume)
    host_key = Path("/etc/ssh/ssh_host_ed25519_key.pub").read_text().split()
    require(host_key[0] == "ssh-ed25519" and run("uname", "-m") == "x86_64", "Unexpected host.")
    server_id = run("/usr/bin/python3", "-I", HERE.parent / "host-enrollment.py", "--instance-id", timeout=10)
    require(matches(server_id, r"[1-9][0-9]{0,14}"), "Invalid instance ID.")
    return dict(project_id=(PRIVATE / "project-id").read_text().strip(),
                server_id=server_id, volume_id=volume, storage_mount=str(ROOT),
                platform="linux/amd64", host_key_sha256=sha256(base64.b64decode(host_key[1], validate=True)),
                compose_project=PROJECT, compose_service="backend",
                ingress_scope_sha256=ingress_scope())


def site():
    def get(name, path, *options):
        return run("curl", "-q", "--noproxy", "*", "-fsS", "--max-time", "12",
                   "--resolve", name + ":443:127.0.0.1", *options, "https://" + name + path)

    domain = "getsituate.com"
    require(get(domain, "/healthz") == "ok" and
            get(domain, "/", "-o", "/dev/null", "-w", "%{http_code}") == "200",
            "Website is unhealthy.")
    for alias in ("www.", "reboot."):
        require(get(alias + domain, "/check", "-o", "/dev/null", "-w", "%{http_code} %{redirect_url}")
                == "301 https://getsituate.com/check", "Website redirect changed.")
    feeds = [get(domain, f"/releases/current/{name}.json") for name in ("download", "update")]
    require(all(json.loads(feed).get("version") for feed in feeds), "Missing release feed.")
    return [sha256(feed.encode()) for feed in feeds]


def checked_image(source, ref, image_id):
    require(matches(ref, DEPLOYED_IMAGE_REF) and matches(image_id, DIGEST), "Invalid image reference.")
    identity, _, platform = run("docker", "image", "inspect", "-f", "{{.Id}} {{.Os}}/{{.Architecture}}",
                                source).partition(" ")
    # Preflight binds the single-platform manifest to its config. Docker's
    # containerd store reports the former as the ID, the classic store the latter.
    require(platform == "linux/amd64" and identity in (image_id, image_digest(ref)),
            "Image ID or architecture mismatch.")
    return identity


def cache_image(ref, image_id):
    require(matches(ref, DEPLOYED_IMAGE_REF) and matches(image_id, DIGEST), "Invalid image reference.")
    run("docker", "--config", PRIVATE, "pull", "--platform", "linux/amd64", ref, timeout=420)
    pulled = checked_image(ref, ref, image_id)
    tag = "situate-backend-verified:" + image_id[7:]
    run("docker", "tag", ref, tag)
    require(checked_image(tag, ref, image_id) == pulled, "Image changed while tagging.")
    archive = ROOT / "candidate.tar"
    try:
        run("docker", "image", "save", "-o", archive, tag, timeout=300)
        run("sync", "-f", archive)
    except Refusal:
        archive.unlink(missing_ok=True)
        raise
    return archive


def stopped_store():
    for service in ("backend", "gateway"):
        require(not run("docker", "ps", "-q", "--filter", f"label=com.docker.compose.project={PROJECT}",
                        "--filter", f"label=com.docker.compose.service={service}"),
                "A stopped service is still running.")
    return store(container("postgres"))


def container(service, project=PROJECT):
    cid = run("docker", "ps", "-q", "--no-trunc", "--filter",
              f"label=com.docker.compose.project={project}", "--filter",
              f"label=com.docker.compose.service={service}")
    require(matches(cid, HEX), f"Expected exactly one running {service} container.")
    return json.loads(run("docker", "inspect", cid))[0]


def sql(cid, statement):
    return run("docker", "exec", "--user", "postgres", cid, "psql", "-XAtqw",
               "-h", "/var/run/postgresql", "-U", "situate", "-d", "situate",
               "-v", "ON_ERROR_STOP=1", "-c", statement)


def verify_dependencies(pg, gateway):
    config = (HERE / "compose.yaml").read_text()
    for image, prefix in ((pg, "postgres:17-alpine"), (gateway, "caddy")):
        refs = re.findall(r"^    image: (" + re.escape(prefix) + "@sha256:" + HEX + ")$", config, re.M)
        require(len(refs) == 1 and run("docker", "image", "inspect", "-f", "{{.Id}}", refs[0]) == image["Image"],
                "Unexpected gateway or PostgreSQL image.")
    require(any(m["Type"] == "bind" and m["Source"] == str(HERE / "Caddyfile")
                and m["Destination"] == "/etc/caddy/Caddyfile" and not m["RW"]
                for m in gateway["Mounts"]), "Unexpected gateway configuration.")
    require(set(gateway["HostConfig"]["PortBindings"]) == {"9443/tcp"}
            and gateway["NetworkSettings"]["Ports"]["9443/tcp"] ==
            [{"HostIp": "127.0.0.1", "HostPort": "25443"}], "Unexpected gateway port binding.")


def verify_edge(gateway):
    edge = container("caddy", "situate-immutable")
    require(edge["Image"] == gateway["Image"] and SOCKET.is_socket()
            and SOCKET.stat().st_uid == 0 and SOCKET.stat().st_mode & 0o777 == 0o600,
            "Unexpected public proxy or socket.")
    for service, source, destination, writable in (
        (edge, HERE / "sync.caddy", "/etc/caddy/sync.caddy", False),
        (edge, SOCKET.parent, "/run/sync", False),
        (gateway, SOCKET.parent, "/run/sync", True),
        (gateway, GATE, "/gate", False),
    ):
        require(any(m["Type"] == "bind" and m["Source"] == str(source) and m["Destination"] == destination
                    and m["RW"] == writable for m in service["Mounts"]), "Unexpected public ingress mount.")


def store(pg):
    require(any(m["Type"] == "bind" and m["Source"] == str(ROOT / "postgres")
                and m["Destination"] == "/var/lib/postgresql/data" and m["RW"]
                for m in pg["Mounts"]), "PostgreSQL uses the wrong mount.")
    return database_info(pg["Id"], HERE / "catalog.sql")


def database_info(cid, catalog):
    info = json.loads(sql(cid, """
        SELECT json_build_object(
            'pg_system_id', (SELECT system_identifier::text FROM pg_control_system()),
            'database_oid', (SELECT oid::text FROM pg_database WHERE datname=current_database()),
            'namespace', encode(namespace,'hex'),
            'postgres_version_num', current_setting('server_version_num')::int,
            'schema', json_build_object('version',version,'fingerprint',encode(fingerprint,'hex')))
        FROM public.service_state CROSS JOIN public.store_format
    """))
    # PostgreSQL qualifies names in pg_get_*def according to the caller's search path.
    definitions = sql(cid, "SET search_path TO pg_catalog, account, sync, public, pg_temp;\n" + catalog.read_text())
    fingerprint = hashlib.sha256("".join(row + "\n" for row in sorted(definitions.splitlines())).encode())
    info["catalog_fingerprint"] = fingerprint.hexdigest()
    require(info["schema"]["fingerprint"] == info["catalog_fingerprint"]
            and matches(info["namespace"], HEX), "Unexpected store catalog or namespace.")
    return info


def runtime_keys():
    path = PRIVATE / "keys.json"
    require(path.is_file() and not path.is_symlink() and path.stat().st_uid == os.geteuid()
            and not path.stat().st_mode & 0o077, "Missing or unsafe runtime key file.")
    keys = parse_json(path.read_bytes())
    require(isinstance(keys, dict) and set(keys) == {"DB_PASSWORD", "PROBE_KEY", "CODE_KEY"}
            and all(matches(value, HEX) for value in keys.values())
            and len(set(keys.values())) == len(keys), "Invalid or reused runtime keys.")
    return keys


class Stack:
    def __init__(self, deployment):
        self.image_id = deployment["image_id"]
        self.image_ref = deployment["image_ref"]
        self.env = {**ENV, **runtime_keys(), "BACKEND_ID": self.image_id[7:]}

    def engine_id(self):
        tag = "situate-backend-verified:" + self.env["BACKEND_ID"]
        return checked_image(tag, self.image_ref, self.image_id)

    def compose(self, *args, initialize=False):
        run("docker", "compose", "--env-file", "/dev/null", "-f", HERE / "compose.yaml", *args,
            env={**self.env, "INITIALIZE": "--initialize" if initialize else ""}, timeout=180)

    def start_database(self, initialize=False):
        if not initialize:
            require((ROOT / "postgres/PG_VERSION").read_text().strip() == "17",
                    "Missing PostgreSQL 17 store; initialization refused.")
        self.compose("up", "--wait", "--pull", "never", "--no-build", "postgres")
        if initialize:
            require(sql(container("postgres")["Id"],
                        "SELECT count(*) FROM pg_namespace WHERE nspname NOT LIKE 'pg_%' "
                        "AND nspname NOT IN ('information_schema','public')") == "0",
                    "Initialization requires an empty database.")

    def start(self, initialize=False):
        self.engine_id()
        self.start_database(initialize)
        self.compose("up", "--wait", "--no-deps", "--force-recreate", "--pull", "never",
                     "--no-build", "backend", "gateway", initialize=initialize)
        self.ready()

    def ready(self):
        for _ in range(45):
            try:
                context = ssl.create_default_context(cafile=str(CA))
                connection = HTTPSConnection("127.0.0.1", 25443, context=context, timeout=3)
                try:
                    for path, key, expected in (("/healthz", "", 403), ("/healthz", self.env["PROBE_KEY"], 200),
                                                ("/readyz", self.env["PROBE_KEY"], 200)):
                        connection.request("GET", path, headers={"X-Situate-Probe": key})
                        response = connection.getresponse()
                        response.read()
                        if response.status != expected:
                            break
                    else:
                        return
                finally:
                    connection.close()
            except (OSError, HTTPException):
                pass
            time.sleep(1)
        raise Refusal("Private HTTPS probe failed.")

    def observe(self):
        app, pg, gateway = [container(name) for name in ("backend", "postgres", "gateway")]
        verify_dependencies(pg, gateway)
        verify_edge(gateway)
        ingress = PROJECT + "_ingress"
        url = f"postgres://situate:{self.env['DB_PASSWORD']}@postgres:5432/situate"
        require(app["Image"] == self.engine_id()
                and f"SITUATE_SYNC_DATABASE_URL={url}" in app["Config"]["Env"]
                and "SITUATE_SYNC_HOSTED_FILE=/run/hosted.json" in app["Config"]["Env"]
                and "--initialize" not in app["Args"]
                and not app["HostConfig"]["PortBindings"] and not pg["HostConfig"]["PortBindings"]
                and set(app["NetworkSettings"]["Networks"]) == {ingress, PROJECT + "_database", PROJECT + "_smtp"}
                and set(pg["NetworkSettings"]["Networks"]) == {PROJECT + "_database"}
                and set(gateway["NetworkSettings"]["Networks"]) == {ingress, PROJECT + "_tunnel"},
                "Unexpected running backend, database or port binding.")
        for network, members in ((ingress, (app, gateway)), (PROJECT + "_database", (app, pg))):
            actual = json.loads(run("docker", "network", "inspect", network))[0]
            require(actual["Internal"] and set(actual["Containers"]) == {m["Id"] for m in members},
                    "Unexpected private network membership.")
        require(app["NetworkSettings"]["Networks"][ingress]["IPAddress"] == BACKEND_IP
                and gateway["NetworkSettings"]["Networks"][ingress]["IPAddress"] == GATEWAY_IP,
                "Unexpected ingress route.")
        self.ready()
        return app["Id"], store(pg)
