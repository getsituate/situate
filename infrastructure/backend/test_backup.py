from contextlib import redirect_stderr, redirect_stdout
import io
import json
import os
from pathlib import Path
import subprocess
import unittest
from unittest.mock import patch

import backup


HERE = Path(__file__).parent
CONTAINER = "c" * 64
NAMESPACE = "f" * 64


class BackupTest(unittest.TestCase):
    def setUp(self):
        self.enterContext(patch.dict(os.environ, {
            "PATH": os.environ["PATH"],
            "BACKUP_COMPOSE_PROJECT": "test-backend",
            "BACKUP_NAMESPACE": NAMESPACE,
            "BACKUP_AGE_RECIPIENT": "age1" + "a" * 58,
            "BACKUP_LOCATION": "fsn1",
            "BACKUP_BUCKET": "example-backups",
            "BACKUP_ACCESS_KEY_ID": "synthetic-id",
            "BACKUP_SECRET_ACCESS_KEY": "synthetic-secret",
            "UNRELATED": "private",
        }, clear=True))
        self.output = self.enterContext(redirect_stderr(io.StringIO()))
        self.enterContext(redirect_stdout(self.output))
        self.dump = self.enterContext(patch.object(subprocess, "Popen"))
        self.process = self.dump.return_value.__enter__.return_value
        self.process.stdout = io.BytesIO(b"private plaintext")
        self.process.wait.return_value = 0
        self.run = self.enterContext(patch.object(subprocess, "run", side_effect=self.execute))
        self.fail = None
        self.client = self.enterContext(patch.object(backup, "client"))
        self.storage = self.client.return_value
        self.storage.upload_file.side_effect = self.upload
        self.storage.head_object.return_value = {"ContentLength": 6}
        self.path = None

    def execute(self, args, *, env, stdin, **kwargs):
        self.assertNotIn("UNRELATED", env)
        self.assertEqual(set(env), {"PATH"})
        if self.fail in args:
            raise subprocess.CalledProcessError(1, ["private"])
        if args[:2] == ["docker", "ps"]:
            result = CONTAINER.encode()
        elif "psql" in args:
            self.assertIn(CONTAINER, args)
            result = NAMESPACE.encode()
        elif args[0] == "age":
            self.assertEqual(stdin.read(), b"private plaintext")
            self.path = Path(args[-1])
            self.path.write_bytes(b"cipher")
            result = b""
        else:
            raise AssertionError(args)
        return subprocess.CompletedProcess(args, 0, stdout=result)

    def upload(self, path, bucket, key):
        self.assertEqual(Path(path).read_bytes(), b"cipher")
        self.assertEqual(bucket, "example-backups")
        self.key = key
        self.assertRegex(key, r"^backend/\d{8}T\d{6}Z-[a-f0-9]{16}\.dump\.age$")

    def test_complete_dump_only_and_verify_uploaded_size(self):
        self.assertEqual(backup.main([]), 0)
        self.assertIn("pg_dump", self.dump.call_args.args[0])
        self.assertIn(CONTAINER, self.dump.call_args.args[0])
        self.assertEqual(set(self.dump.call_args.kwargs["env"]), {"PATH"})
        self.client.assert_called_once_with("fsn1", "synthetic-id", "synthetic-secret")
        self.storage.head_object.assert_called_once_with(Bucket="example-backups", Key=self.key)
        self.assertIn(self.key, self.output.getvalue())
        self.assertFalse(self.path.exists())

    def test_wrong_store_and_ambiguous_container_stop_before_dump(self):
        os.environ["BACKUP_NAMESPACE"] = "0" * 64
        self.assertEqual(backup.main([]), 1)
        self.run.side_effect = None
        self.run.return_value.stdout = (CONTAINER + "\n" + CONTAINER).encode()
        self.assertEqual(backup.main([]), 1)
        self.dump.assert_not_called()

    def test_short_dump_or_failed_encryption_never_reaches_storage(self):
        self.process.wait.return_value = 1
        self.assertEqual(backup.main([]), 1)
        self.assertFalse(self.path.exists())
        self.fail = "age"
        self.process.stdout = io.BytesIO(b"private plaintext")
        self.assertEqual(backup.main([]), 1)
        self.client.assert_not_called()
        self.assertNotIn("private", self.output.getvalue())

    def test_upload_error_or_size_mismatch_fails_and_removes_file(self):
        self.storage.upload_file.side_effect = RuntimeError("private")
        self.assertEqual(backup.main([]), 1)
        self.assertFalse(self.path.exists())
        self.assertNotIn("private", self.output.getvalue())
        self.storage.head_object.assert_not_called()
        self.storage.upload_file.side_effect = self.upload
        self.process.stdout = io.BytesIO(b"private plaintext")
        self.storage.head_object.return_value = {"ContentLength": 5}
        self.assertEqual(backup.main([]), 1)
        self.assertFalse(self.path.exists())

    def test_rejects_non_hetzner_destination(self):
        os.environ["BACKUP_LOCATION"] = "fsn1.example.test"
        self.assertEqual(backup.main([]), 1)
        self.client.assert_not_called()

    def test_failure_notification_is_static_and_rejects_redirects(self):
        with patch.object(backup, "HTTPSConnection") as https:
            self.assertEqual(backup.main(["notify"]), 1)
            https.assert_not_called()
            os.environ["BACKUP_SLACK_WEBHOOK_URL"] = "https://hooks.slack.com/services/A/B/private"
            response = https.return_value.getresponse.return_value
            response.status = 302
            self.assertEqual(backup.main(["notify"]), 1)
            response.status = 200
            response.read.return_value = b"ok"
            self.assertEqual(backup.main(["notify"]), 0)
            body = https.return_value.request.call_args.args[2]
            self.assertIn("backup failed", json.loads(body)["text"])
            os.environ["MONITOR_UNIT"] = "situate-backend-health.service"
            self.assertEqual(backup.main(["notify"]), 0)
            self.assertIn(b"readiness", https.return_value.request.call_args.args[2])
            self.assertNotIn(b"private", body)
            self.assertNotIn("private", self.output.getvalue())
            self.run.assert_not_called()

    def test_daily_schedule_failure_unit_and_scoped_expiration(self):
        timer = (HERE / "situate-backup.timer").read_text()
        self.assertIn("OnCalendar=*-*-* 02:15:00 UTC", timer)
        self.assertIn("Persistent=true", timer)
        service = (HERE / "situate-backup.service").read_text()
        self.assertIn("OnFailure=situate-backup-alert.service", service)
        self.assertIn("ExecStart=/usr/bin/flock -n /var/lib/situate-backup/transfer.lock ", service)
        self.assertIn("backup.py notify", (HERE / "situate-backup-alert.service").read_text())
        rule, = json.loads((HERE / "backup-lifecycle.json").read_text())["Rules"]
        self.assertEqual(rule["Status"], "Enabled")
        self.assertEqual(rule["Prefix"], "backend/")
        self.assertEqual(rule["Expiration"]["Days"], 7)
        self.assertEqual(rule["AbortIncompleteMultipartUpload"]["DaysAfterInitiation"], 1)
