"""Nightly encrypted PostgreSQL backup for the hosted Situate backend."""

from datetime import datetime, timezone
from http.client import HTTPSConnection
import os
from pathlib import Path
import re
import secrets
import subprocess
import sys
import tempfile


class BackupError(Exception):
    pass


def setting(name, pattern=r"[^\s]+"):
    value = os.environ.get("BACKUP_" + name, "")
    if not re.fullmatch(pattern, value):
        raise BackupError(f"Missing or invalid BACKUP_{name}.")
    return value


def command(stage, args, *, stdin=subprocess.DEVNULL):
    try:
        return subprocess.run(
            args, check=True, stdin=stdin, stdout=subprocess.PIPE,
            stderr=subprocess.DEVNULL, env={"PATH": os.environ["PATH"]},
        ).stdout.strip()
    except (OSError, subprocess.CalledProcessError):
        raise BackupError(f"{stage} failed.") from None


def postgres():
    project = setting("COMPOSE_PROJECT", r"[a-z0-9][a-z0-9_-]*")
    namespace = setting("NAMESPACE", r"[0-9a-f]{64}")
    container = command("PostgreSQL discovery", [
        "docker", "ps", "--no-trunc", "--quiet",
        "--filter", f"label=com.docker.compose.project={project}",
        "--filter", "label=com.docker.compose.service=postgres",
    ])
    if not re.fullmatch(rb"[0-9a-f]{64}", container):
        raise BackupError("Expected one running PostgreSQL container.")
    execute = ["docker", "exec", "--user", "postgres", container.decode()]
    database = ["-h", "/var/run/postgresql", "-U", "situate", "-d", "situate", "-w"]
    observed = command("Store check", [
        *execute, "psql", *database, "-XAt", "-v", "ON_ERROR_STOP=1", "-c",
        "SELECT encode(namespace,'hex') FROM public.service_state WHERE id=1",
    ])
    if observed != namespace.encode():
        raise BackupError("Unexpected store namespace.")
    return [*execute, "pg_dump", *database, "--format=custom"]


def encrypted_dump(path):
    recipient = setting("AGE_RECIPIENT", r"age1(pq1)?[a-z02-9]+")
    dump = postgres()
    with subprocess.Popen(
        dump, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
        stderr=subprocess.DEVNULL, env={"PATH": os.environ["PATH"]},
    ) as process:
        with process.stdout as stream:
            command("Encryption", ["age", "-r", recipient, "-o", str(path)], stdin=stream)
        # age can succeed on a short stream when the producer fails.
        if process.wait() != 0 or path.stat().st_size == 0:
            raise BackupError("PostgreSQL dump failed.")


def client(location, access, secret):
    import boto3
    from botocore.config import Config

    return boto3.client(
        "s3", region_name=location, endpoint_url=f"https://{location}.your-objectstorage.com",
        aws_access_key_id=access, aws_secret_access_key=secret,
        config=Config(signature_version="s3v4", retries={"total_max_attempts": 1}),
    )


def upload(path):
    location = setting("LOCATION", r"fsn1|nbg1|hel1")
    bucket = setting("BUCKET", r"[a-z0-9][a-z0-9-]{1,61}[a-z0-9]")
    storage = client(location, setting("ACCESS_KEY_ID"), setting("SECRET_ACCESS_KEY"))
    stamp = datetime.now(timezone.utc).strftime("%Y%m%dT%H%M%SZ")
    key = f"backend/{stamp}-{secrets.token_hex(8)}.dump.age"
    try:
        storage.upload_file(str(path), bucket, key)
        size = storage.head_object(Bucket=bucket, Key=key)["ContentLength"]
    except Exception:
        raise BackupError("Upload or object verification failed.") from None
    if size != path.stat().st_size:
        raise BackupError("Unexpected backup size.")
    print(f"Verified encrypted object size: {key}")


def notify():
    url = setting("SLACK_WEBHOOK_URL", r"https://hooks\.slack\.com/services/[A-Za-z0-9]+/[A-Za-z0-9]+/[A-Za-z0-9]+")
    message = b'{"text":"Situate backend backup failed. Check situate-backup.service and the last verified backup."}'
    if os.environ.get("MONITOR_UNIT") == "situate-backend-health.service":
        message = b'{"text":"Check Situate backend readiness, storage and backup age in situate-backend-health.service."}'
    connection = HTTPSConnection("hooks.slack.com", timeout=10)
    try:
        connection.request(
            "POST", url.removeprefix("https://hooks.slack.com"),
            message,
            {"Content-Type": "application/json"},
        )
        response = connection.getresponse()
        if response.status != 200 or response.read(16).strip() != b"ok":
            raise BackupError("Backup notification rejected.")
    finally:
        connection.close()


def main(args):
    try:
        if args == ["notify"]:
            notify()
        elif not args:
            with tempfile.TemporaryDirectory(prefix="situate-backup-") as directory:
                path = Path(directory) / "database.dump.age"
                encrypted_dump(path)
                upload(path)
        else:
            raise BackupError("Usage: backup.py [notify]")
        return 0
    except BackupError as error:
        print(error, file=sys.stderr)
    except Exception:
        # Process arguments, relay responses and provider errors can contain credentials.
        print("Backup operation failed.", file=sys.stderr)
    return 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
