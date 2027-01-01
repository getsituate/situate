"""Verify the state host store and the ingress configuration used for image qualification."""

import hashlib
from ipaddress import IPv4Network
import json
from pathlib import Path
import re
import subprocess

from preflight import Refusal, matches, require, sha256


HERE = Path(__file__).resolve().parent
ROOT = Path("/srv/situate-backend")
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


def ingress_scope():
    return sha256(b"\0".join((HERE / name).read_bytes() for name in ("Caddyfile", "compose.yaml", "sync.caddy")))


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
