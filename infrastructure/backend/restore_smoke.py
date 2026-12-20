"""Offline dump and restore rehearsal. Requires Docker, age and age-keygen."""

import os
from pathlib import Path
import secrets
import subprocess
import tempfile
import time
from unittest.mock import patch

from backup import encrypted_dump


ROOT = Path(__file__).resolve().parents[2]
IMAGE = "postgres@sha256:f9cf3e1f0066f0eb0c48707d864f0ac5941e9ff454a072077d97a4d278d07d73"
NAMESPACE = "ab" * 32
SEED = f"""
INSERT INTO public.service_state (id,namespace,account_bytes,staging_bytes)
VALUES (1,decode('{NAMESPACE}','hex'),1000,1000);
INSERT INTO account.accounts VALUES ('owner','test@example.test');
INSERT INTO account.devices VALUES ('owner','device',repeat('x',32)::bytea,'test');
INSERT INTO account.sessions VALUES ('00000000-0000-4000-8000-000000000001',
    repeat('s',32)::bytea,'owner','device');
INSERT INTO sync.workspaces (copy_id,account_id,creator_id,creation_id,reservation_expires_at)
VALUES ('copy','owner','device',repeat('y',32)::bytea,86400);
INSERT INTO sync.workspace_log (copy_id,counter,kind,device_id,operation,entry_hash,entry,record)
VALUES ('copy',0,'genesis','device',repeat('g',32)::bytea,repeat('h',32)::bytea,
        'start',repeat('r',106)::bytea),
       ('copy',1,'publish','device',repeat('p',32)::bytea,repeat('i',32)::bytea,
        'publication',NULL);
"""
CHECK = b"""
SELECT encode(namespace,'hex'), email, convert_from(entry,'UTF8'),
       (SELECT count(*) FROM account.sessions)
FROM public.service_state, account.accounts, sync.workspace_log WHERE counter=1;
"""


def rehearse(container, root):
    execute = ["docker", "exec", "-i", "--user", "postgres", container]

    def sql(database, statement):
        return subprocess.check_output(
            [*execute, "psql", "-XAtq", "-v", "ON_ERROR_STOP=1", "-U", "situate", "-d", database],
            input=statement,
        ).strip()

    for _ in range(60):
        if not subprocess.run([*execute, "pg_isready", "-q", "-h", "127.0.0.1",
                               "-U", "situate", "-d", "situate"]).returncode:
            break
        time.sleep(0.5)
    else:
        raise RuntimeError("Disposable database did not start.")
    sql("situate", (ROOT / "services/backend/src/schema.sql").read_bytes() + SEED.encode())
    key = root / "identity"
    subprocess.run(["age-keygen", "-o", key], check=True, stderr=subprocess.DEVNULL)
    recipient = subprocess.check_output(["age-keygen", "-y", key], text=True).strip()
    archive = root / "database.dump.age"
    with patch.dict(os.environ, BACKUP_AGE_RECIPIENT=recipient, BACKUP_NAMESPACE=NAMESPACE):
        encrypted_dump(archive)
    sql("situate", b"DELETE FROM account.sessions; CREATE DATABASE restored;")
    # Only the small synthetic fixture is decrypted in memory.
    data = subprocess.check_output(["age", "-d", "-i", key, archive])
    subprocess.run([*execute, "pg_restore", "--exit-on-error", "--no-owner", "--no-acl",
                    "-U", "situate", "-d", "restored"], input=data, check=True)
    expected = f"{NAMESPACE}|test@example.test|publication|".encode()
    if sql("situate", CHECK) != expected + b"0" or sql("restored", CHECK) != expected + b"1":
        raise RuntimeError("Restored publication or session boundary did not match.")
    print("Restored the synthetic publication and confirmed the restored session is stale.")


def main():
    project = "backup-test-" + secrets.token_hex(12)
    with tempfile.TemporaryDirectory() as directory:
        container = subprocess.check_output([
            "docker", "run", "--pull=never", "--rm", "-d", "--network=none",
            "--tmpfs", "/var/lib/postgresql/data",
            "--label", f"com.docker.compose.project={project}",
            "--label", "com.docker.compose.service=postgres",
            "-e", "POSTGRES_HOST_AUTH_METHOD=trust", "-e", "POSTGRES_USER=situate", IMAGE,
        ], text=True).strip()
        try:
            with patch.dict(os.environ, BACKUP_COMPOSE_PROJECT=project):
                rehearse(container, Path(directory))
        finally:
            subprocess.run(["docker", "rm", "-f", container], check=True, stdout=subprocess.DEVNULL)


if __name__ == "__main__":
    main()
