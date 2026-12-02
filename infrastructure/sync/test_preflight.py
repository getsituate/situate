import copy
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

from preflight import Refusal, check


PACKAGE = "ghcr.io/getsituate/situate-sync"
SOURCE = "a" * 40


def digest(hex_digit):
    return "sha256:" + hex_digit * 64


def image(hex_digit):
    return f"{PACKAGE}@{digest(hex_digit)}"


def inputs(action="rollout"):
    target = {
        "project_id": "synthetic-rehearsal",
        "server_id": "1001",
        "volume_id": "1002",
        "host_key_sha256": digest("f"),
        "platform": "linux/amd64",
        "pg_system_id": "1003",
        "database_oid": "1004",
    }
    schema = {"version": 1, "fingerprint": "e" * 64}
    candidate = "b" if action == "rollout" else "d"
    publication = {
        "source_sha": SOURCE,
        "platform": "linux/amd64",
        "image_id": digest("a"),
        "digest": digest(candidate),
        "image_ref": image(candidate),
        "tag": f"{PACKAGE}:sha-{SOURCE}-42-1",
        "run": "https://github.com/getsituate/situate/actions/runs/42/attempts/1",
        "checks": ["cargo fmt", "cargo clippy", "cargo test", "Docker startup and store reuse"],
    }

    def deployment(hex_digit):
        return {"target": target.copy(), "image_ref": image(hex_digit), "schema": schema.copy()}

    return publication, {
        "action": action,
        "review": {"image_ref": image(candidate), "source_sha": SOURCE,
                   "run": publication["run"], "schema": schema.copy()},
        "target": target,
        "live": {**deployment("c"), "operation": "settled"},
        "current": deployment("c"),
        "previous": deployment("d"),
    }


class PreflightTests(unittest.TestCase):
    def test_rollout_and_rollback_accept_matching_inputs_without_mutating_them(self):
        for action in ("rollout", "rollback"):
            with self.subTest(action=action):
                original = inputs(action)
                supplied = copy.deepcopy(original)
                check(*supplied)
                self.assertEqual(original, supplied)

    def test_rejects_mutable_foreign_inconsistent_or_unreviewed_publication(self):
        cases = (
            ("image_ref", f"{PACKAGE}:latest"),
            ("image_ref", image("b").replace("getsituate", "other")),
            ("digest", digest("2")),
            ("digest", digest("B")),
            ("tag", f"{PACKAGE}:sha-{SOURCE}-41-1"),
            ("run", "https://github.com/getsituate/situate/actions/runs/42/attempts/2"),
            ("image_id", "b" * 64),
            ("platform", "linux/arm64"),
            ("checks", ["cargo test"]),
        )
        for key, value in cases:
            with self.subTest(key=key, value=value):
                publication, evidence = inputs()
                publication[key] = value
                with self.assertRaisesRegex(Refusal, "publication|Publication"):
                    check(publication, evidence)
        for key, value in (("source_sha", "2" * 40), ("image_ref", image("2")),
                           ("run", inputs()[0]["run"].replace("/42/", "/43/"))):
            with self.subTest(unreviewed=key):
                publication, evidence = inputs()
                evidence["review"][key] = value
                with self.assertRaisesRegex(Refusal, "reviewed digest, source and run"):
                    check(publication, evidence)

    def test_refuses_different_live_host_or_store_and_foreign_history(self):
        for key in inputs()[1]["target"]:
            with self.subTest(live_binding=key):
                publication, evidence = inputs()
                changed = digest("1") if key == "host_key_sha256" else "1234"
                evidence["live"]["target"][key] = changed
                with self.assertRaisesRegex(Refusal, "target binding|Live target"):
                    check(publication, evidence)
        for record in ("current", "previous"):
            with self.subTest(settled_binding=record):
                publication, evidence = inputs("rollback")
                evidence[record]["target"]["database_oid"] = "1234"
                with self.assertRaisesRegex(Refusal, f"binding does not match in {record}"):
                    check(publication, evidence)

    def test_refuses_pending_unknown_or_unreported_operation_for_both_actions(self):
        for action in ("rollout", "rollback"):
            for operation in ("pending", "unknown", None, False):
                with self.subTest(action=action, operation=operation):
                    publication, evidence = inputs(action)
                    evidence["live"]["operation"] = operation
                    with self.assertRaisesRegex(Refusal, "unresolved operation"):
                        check(publication, evidence)
            publication, evidence = inputs(action)
            del evidence["live"]["operation"]
            with self.assertRaisesRegex(Refusal, "Invalid fields in live observation"):
                check(publication, evidence)

    def test_refuses_live_drift_and_candidate_schema_mismatch(self):
        publication, evidence = inputs()
        evidence["live"]["image_ref"] = image("1")
        with self.assertRaisesRegex(Refusal, "Running digest"):
            check(publication, evidence)
        for section, reason in (("live", "Live schema"), ("review", "Reviewed image")):
            for key, value in (("version", 2), ("fingerprint", "1" * 64)):
                with self.subTest(section=section, key=key):
                    publication, evidence = inputs()
                    evidence[section]["schema"][key] = value
                    with self.assertRaisesRegex(Refusal, reason):
                        check(publication, evidence)
        publication, evidence = inputs()
        evidence["live"]["schema"]["version"] = True
        with self.assertRaisesRegex(Refusal, "Invalid schema"):
            check(publication, evidence)

    def test_refuses_rollback_after_migration_even_with_matching_review(self):
        for key, value in (("version", 2), ("fingerprint", "1" * 64)):
            with self.subTest(key=key):
                publication, evidence = inputs("rollback")
                for section in ("live", "current", "review"):
                    evidence[section]["schema"][key] = value
                with self.assertRaisesRegex(Refusal, "Previous deployment does not match the live schema"):
                    check(publication, evidence)
                evidence["action"] = "rollout"
                with self.assertRaisesRegex(Refusal, "Use rollback"):
                    check(publication, evidence)

    def test_allows_forward_fix_after_migration_is_settled(self):
        publication, evidence = inputs()
        for section in ("current", "live", "review"):
            evidence[section]["schema"] = {"version": 2, "fingerprint": "1" * 64}
        check(publication, evidence)

    def test_only_exact_previous_digest_can_be_selected_for_rollback(self):
        publication, evidence = inputs()
        evidence["previous"] = None
        check(publication, evidence)
        evidence["action"] = "rollback"
        with self.assertRaisesRegex(Refusal, "recorded previous digest"):
            check(publication, evidence)
        evidence["previous"] = inputs()[1]["previous"]
        with self.assertRaisesRegex(Refusal, "recorded previous digest"):
            check(publication, evidence)

    def test_cli_with_workflow_record_and_duplicate_or_invalid_local_input(self):
        publication, evidence = inputs()
        with tempfile.TemporaryDirectory() as directory:
            receipt = Path(directory) / "sync-image-provenance.json"
            observed = Path(directory) / "preflight-input.json"
            receipt.write_text(json.dumps(publication), encoding="utf-8")
            command = [sys.executable, "-B", str(Path(__file__).with_name("preflight.py")), receipt, observed]
            observed.write_text(json.dumps(evidence), encoding="utf-8")
            result = subprocess.run(command, capture_output=True, text=True, check=True)
            self.assertEqual(result.stdout.strip(), "Offline input checks passed.")
            self.assertEqual(result.stderr, "")
            for payload, reason in ((b'{"action":"rollout","action":"rollback"}', "Duplicate field"),
                                    (b"\xff", "Invalid UTF-8 JSON"),
                                    (b" " * (64 * 1024 + 1), "exceeds 64 KiB"),
                                    (b'"unrecognized-evidence"', "Invalid fields")):
                with self.subTest(reason=reason):
                    observed.write_bytes(payload)
                    result = subprocess.run(command, capture_output=True, text=True)
                    self.assertEqual(result.returncode, 1)
                    self.assertIn(reason, result.stderr)
                    self.assertNotIn("unrecognized-evidence", result.stderr)
                    self.assertEqual(result.stdout, "")


if __name__ == "__main__":
    unittest.main()
