import copy
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

from preflight import Refusal, check, predecessor_hash, sha256


PACKAGE = "ghcr.io/getsituate/situate-backend"
LEGACY_PACKAGE = "ghcr.io/getsituate/situate-sync"
SOURCE = "a" * 40


def digest(hex_digit):
    return "sha256:" + hex_digit * 64


def image(hex_digit):
    return f"{PACKAGE}@{digest(hex_digit)}"


def encode(value):
    return json.dumps(value).encode("utf-8")


def seal(publication, evidence):
    receipt = encode(publication)
    evidence["review"]["receipt_sha256"] = sha256(receipt)
    return receipt


def inputs(action="rollout", *, manifest_config=None, index=False, package=PACKAGE):
    target = {
        "project_id": "synthetic-rehearsal",
        "server_id": "1001",
        "host_key_sha256": digest("f"),
        "platform": "linux/amd64",
        "compose_project": "backend-rehearsal",
        "compose_service": "backend",
        "volume_id": "1002",
        "storage_mount": "/mnt/sync-rehearsal",
        "pg_system_id": "1003",
        "database_oid": "1004",
        "ingress_scope_sha256": digest("2"),
    }
    image_id = digest("a")
    manifest = {
        "schemaVersion": 2,
        "mediaType": "application/vnd.docker.distribution.manifest.v2+json",
        "config": {"digest": manifest_config or image_id},
        "layers": [{"digest": digest("6")}],
    }
    if index:
        manifest["manifests"] = []
    raw_manifest = encode(manifest)
    publication = {
        "source_sha": SOURCE,
        "platform": "linux/amd64",
        "image_id": image_id,
        "digest": sha256(raw_manifest),
        "image_ref": f"{package}@{sha256(raw_manifest)}",
        "tag": f"{package}:sha-{SOURCE}-42-1",
        "run": "https://github.com/getsituate/situate/actions/runs/42/attempts/1",
        "checks": ["cargo fmt", "cargo clippy", "cargo test", "Docker startup and store reuse"],
    }
    schema_format = {"version": 1, "fingerprint": "e" * 64}
    db_format = {"postgres_version_num": 180002, "schema": schema_format}
    current_runtime = {"image_ref": image("c"), "image_id": digest("b"), "container_id": "3" * 64}
    fence = {"observation_id": "lease-1", "journal_generation": "gen-2"}
    previous_identity = {"image_ref": image("d"), "image_id": digest("d")}
    if action == "rollback":
        previous_identity = {key: publication[key] for key in previous_identity}
    previous = {"target": target.copy(), **previous_identity, **copy.deepcopy(db_format),
                "container_id": "4" * 64, "journal_generation": "gen-1"}

    def observed(*binding, **extra):
        return {"fence": fence.copy(), **{key: target[key] for key in binding}, **extra}

    evidence = {
        "action": action,
        "review": {
            **{key: publication[key] for key in ("image_ref", "source_sha", "run")},
            "qualification": {"image_ref": publication["image_ref"], "image_id": image_id,
                              **copy.deepcopy(db_format), "catalog_fingerprint": schema_format["fingerprint"]},
        },
        "target": target,
        "fence": fence,
        "live": {
            "host": observed("project_id", "server_id", "host_key_sha256", "platform"),
            "container": observed("compose_project", "compose_service", **current_runtime),
            "store": observed("volume_id", "storage_mount", "pg_system_id", "database_oid",
                              container_id=current_runtime["container_id"],
                              **copy.deepcopy(db_format), catalog_fingerprint=schema_format["fingerprint"]),
            "ingress": observed("ingress_scope_sha256", container_id=current_runtime["container_id"]),
            "journal": observed(operation="settled", previous_sha256=predecessor_hash(previous),
                                older_image_refs=[image("f")]),
        },
        "current": {"target": target.copy(), **current_runtime, **copy.deepcopy(db_format),
                    "journal_generation": "gen-2"},
        "previous": previous,
    }
    return seal(publication, evidence), raw_manifest, evidence


class PreflightTests(unittest.TestCase):
    def test_legacy_image_is_only_eligible_as_the_exact_rollback_predecessor(self):
        receipt, manifest, evidence = inputs("rollback", package=LEGACY_PACKAGE)
        check(receipt, manifest, evidence)
        receipt, manifest, evidence = inputs(package=LEGACY_PACKAGE)
        with self.assertRaisesRegex(Refusal, "image repository is not allowed"):
            check(receipt, manifest, evidence)

    def test_repository_rename_does_not_make_an_already_used_digest_new(self):
        receipt, manifest, evidence = inputs()
        alias = f"{LEGACY_PACKAGE}@{sha256(manifest)}"
        journal = evidence["live"]["journal"]
        journal["older_image_refs"] = [alias]
        with self.assertRaisesRegex(Refusal, "An older deployment"):
            check(receipt, manifest, evidence)
        journal["older_image_refs"] = []
        evidence["current"]["image_ref"] = alias
        evidence["live"]["container"]["image_ref"] = alias
        with self.assertRaisesRegex(Refusal, "already running"):
            check(receipt, manifest, evidence)

    def test_rollout_and_planned_rollback_accept_matching_inputs_without_mutating_them(self):
        for action in ("rollout", "rollback"):
            with self.subTest(action=action):
                original = inputs(action)
                supplied = copy.deepcopy(original)
                check(*supplied)
                self.assertEqual(original, supplied)

    def test_receipt_pin_is_over_exact_original_bytes(self):
        receipt, manifest, evidence = inputs()
        for replacement in (receipt + b"\n", encode({**json.loads(receipt), "image_id": digest("7")})):
            with self.assertRaisesRegex(Refusal, "receipt bytes"):
                check(replacement, manifest, evidence)
        del evidence["review"]["receipt_sha256"]
        with self.assertRaisesRegex(Refusal, "Invalid fields in review"):
            check(receipt, manifest, evidence)

    def test_binds_manifest_bytes_and_config_to_tested_image(self):
        receipt, manifest, evidence = inputs()
        with self.assertRaisesRegex(Refusal, "Raw manifest bytes"):
            check(receipt, manifest + b"\n", evidence)
        with self.assertRaisesRegex(Refusal, "Manifest config digest"):
            check(*inputs(manifest_config=digest("7")))
        with self.assertRaisesRegex(Refusal, "single image manifest"):
            check(*inputs(index=True))

    def test_rejects_mutable_foreign_inconsistent_or_unreviewed_publication(self):
        cases = (
            ("image_ref", f"{PACKAGE}:latest"), ("image_ref", "ghcr.io/other/sync@" + digest("b")),
            ("digest", digest("B")), ("tag", f"{PACKAGE}:sha-{SOURCE}-41-1"),
            ("run", "https://github.com/getsituate/situate/actions/runs/42/attempts/2"),
            ("platform", "linux/arm64"), ("checks", ["cargo test"]),
        )
        for key, value in cases:
            with self.subTest(key=key):
                receipt, manifest, evidence = inputs()
                publication = {**json.loads(receipt), key: value}
                with self.assertRaisesRegex(Refusal, "publication|Publication"):
                    check(seal(publication, evidence), manifest, evidence)
        for key, value in (("source_sha", "2" * 40), ("image_ref", image("2")),
                           ("run", "https://github.com/getsituate/situate/actions/runs/43/attempts/1")):
            with self.subTest(unreviewed=key):
                receipt, manifest, evidence = inputs()
                evidence["review"][key] = value
                with self.assertRaisesRegex(Refusal, "reviewed digest, source and run"):
                    check(receipt, manifest, evidence)

    def test_refuses_cross_target_host_compose_store_ingress_and_history(self):
        for section in ("host", "container", "store", "ingress"):
            for key in inputs()[2]["target"].keys() & inputs()[2]["live"][section].keys():
                with self.subTest(section=section, key=key):
                    receipt, manifest, evidence = inputs()
                    evidence["live"][section][key] = "different"
                    with self.assertRaisesRegex(Refusal, "Live target"):
                        check(receipt, manifest, evidence)
        for section in ("current", "previous"):
            with self.subTest(section=section):
                receipt, manifest, evidence = inputs("rollback")
                evidence[section]["target"]["database_oid"] = "1234"
                with self.assertRaisesRegex(Refusal, f"binding does not match in {section}"):
                    check(receipt, manifest, evidence)

    def test_refuses_stale_or_mixed_fence_and_journal_generation(self):
        for section in inputs()[2]["live"]:
            for key in ("observation_id", "journal_generation"):
                with self.subTest(section=section, key=key):
                    receipt, manifest, evidence = inputs()
                    evidence["live"][section]["fence"][key] = "different"
                    with self.assertRaisesRegex(Refusal, "share the deployment fence"):
                        check(receipt, manifest, evidence)
        receipt, manifest, evidence = inputs()
        evidence["current"]["journal_generation"] = "gen-1"
        with self.assertRaisesRegex(Refusal, "observed journal generation"):
            check(receipt, manifest, evidence)

    def test_refuses_wrong_container_or_runtime_image(self):
        for section in ("store", "ingress"):
            with self.subTest(section=section):
                receipt, manifest, evidence = inputs()
                evidence["live"][section]["container_id"] = "4" * 64
                with self.assertRaisesRegex(Refusal, "bind to the running container"):
                    check(receipt, manifest, evidence)
        for key in ("container_id", "image_id", "image_ref"):
            with self.subTest(key=key):
                receipt, manifest, evidence = inputs()
                evidence["current"][key] = {"container_id": "4" * 64, "image_id": digest("4"),
                                            "image_ref": image("4")}[key]
                with self.assertRaisesRegex(Refusal, "does not match the settled deployment"):
                    check(receipt, manifest, evidence)

    def test_refuses_pending_unknown_or_unreported_operation_for_both_actions(self):
        for action in ("rollout", "rollback"):
            for operation in ("pending", "failed-readiness", "unknown", None, False):
                with self.subTest(action=action, operation=operation):
                    receipt, manifest, evidence = inputs(action)
                    evidence["live"]["journal"]["operation"] = operation
                    with self.assertRaisesRegex(Refusal, "unresolved operation"):
                        check(receipt, manifest, evidence)
            receipt, manifest, evidence = inputs(action)
            del evidence["live"]["journal"]["operation"]
            with self.assertRaisesRegex(Refusal, "Invalid fields in journal observation"):
                check(receipt, manifest, evidence)

    def test_requires_exact_digest_postgres_and_catalog_qualification(self):
        for key, value, reason in (
            ("image_ref", image("1"), "reviewed manifest"), ("image_id", digest("1"), "tested image ID"),
            ("postgres_version_num", 180003, "live PostgreSQL version"),
            ("schema", {"version": 2, "fingerprint": "e" * 64}, "live PostgreSQL version"),
            ("catalog_fingerprint", "1" * 64, "Catalog does not match"),
        ):
            with self.subTest(key=key):
                receipt, manifest, evidence = inputs()
                evidence["review"]["qualification"][key] = value
                with self.assertRaisesRegex(Refusal, reason):
                    check(receipt, manifest, evidence)
        receipt, manifest, evidence = inputs()
        del evidence["review"]["qualification"]
        with self.assertRaisesRegex(Refusal, "Invalid fields in review"):
            check(receipt, manifest, evidence)

    def test_refuses_store_drift(self):
        for key, value, reason in (
            ("postgres_version_num", 180003, "settled deployment"),
            ("schema", {"version": 2, "fingerprint": "e" * 64}, "settled deployment"),
            ("catalog_fingerprint", "1" * 64, "Catalog does not match"),
        ):
            with self.subTest(key=key):
                receipt, manifest, evidence = inputs()
                evidence["live"]["store"][key] = value
                with self.assertRaisesRegex(Refusal, reason):
                    check(receipt, manifest, evidence)

    def test_refuses_planned_rollback_after_format_change_even_with_matching_review(self):
        changed_formats = (
            {"postgres_version_num": 180003},
            {"schema": {"version": 2, "fingerprint": "e" * 64}},
            {"schema": {"version": 1, "fingerprint": "1" * 64}, "catalog_fingerprint": "1" * 64},
        )
        for changed in changed_formats:
            with self.subTest(changed=changed):
                receipt, manifest, evidence = inputs("rollback")
                for section in (evidence["live"]["store"], evidence["review"]["qualification"]):
                    section.update(changed)
                evidence["current"].update({key: value for key, value in changed.items()
                                            if key != "catalog_fingerprint"})
                with self.assertRaisesRegex(Refusal, "Previous deployment image or store format"):
                    check(receipt, manifest, evidence)
                evidence["action"] = "rollout"
                with self.assertRaisesRegex(Refusal, "Use rollback"):
                    check(receipt, manifest, evidence)

    def test_rollback_requires_previous_config_image_id(self):
        receipt, manifest, evidence = inputs("rollback")
        evidence["previous"]["image_id"] = digest("7")
        evidence["live"]["journal"]["previous_sha256"] = predecessor_hash(evidence["previous"])
        with self.assertRaisesRegex(Refusal, "Previous deployment image or store format"):
            check(receipt, manifest, evidence)

    def test_refuses_older_record_substituted_for_journal_predecessor(self):
        receipt, manifest, evidence = inputs("rollback")
        older = {**evidence["previous"], "journal_generation": "gen-0"}
        immediate = {**evidence["previous"], "image_ref": image("5"), "image_id": digest("5")}
        journal = evidence["live"]["journal"]
        journal["older_image_refs"].append(older["image_ref"])
        journal["previous_sha256"] = predecessor_hash(immediate)
        evidence["previous"] = older
        with self.assertRaisesRegex(Refusal, "predecessor does not match the fenced journal"):
            check(receipt, manifest, evidence)

    def test_refuses_unrelated_or_older_rollback_and_older_rollout(self):
        receipt, manifest, evidence = inputs()
        journal = evidence["live"]["journal"]
        previous = evidence["previous"]
        evidence["previous"] = None
        journal["previous_sha256"] = None
        check(receipt, manifest, evidence)
        evidence["action"] = "rollback"
        with self.assertRaisesRegex(Refusal, "recorded previous digest"):
            check(receipt, manifest, evidence)
        evidence["previous"] = previous
        journal["previous_sha256"] = predecessor_hash(previous)
        journal["older_image_refs"].append(evidence["review"]["image_ref"])
        with self.assertRaisesRegex(Refusal, "recorded previous digest"):
            check(receipt, manifest, evidence)
        evidence["action"] = "rollout"
        with self.assertRaisesRegex(Refusal, "An older deployment"):
            check(receipt, manifest, evidence)

    def test_cli_with_workflow_record_and_duplicate_or_invalid_local_input(self):
        receipt_bytes, manifest_bytes, evidence = inputs()
        with tempfile.TemporaryDirectory() as directory:
            receipt = Path(directory) / "sync-image-provenance.json"
            manifest = Path(directory) / "manifest.json"
            observed = Path(directory) / "preflight-input.json"
            receipt.write_bytes(receipt_bytes)
            manifest.write_bytes(manifest_bytes)
            observed.write_bytes(encode(evidence))
            command = [sys.executable, "-B", str(Path(__file__).with_name("preflight.py")),
                       receipt, manifest, observed]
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
