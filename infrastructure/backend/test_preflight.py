import copy
import json
import unittest
from unittest.mock import patch

import deploy
from preflight import Refusal, parse_json, publication_matches_review, sha256


PACKAGE = "ghcr.io/getsituate/situate-backend"
LEGACY_PACKAGE = "ghcr.io/getsituate/situate-sync"
SOURCE = "a" * 40


def digest(hex_digit):
    return "sha256:" + hex_digit * 64


def image(hex_digit):
    return f"{PACKAGE}@{digest(hex_digit)}"


def encode(value):
    return json.dumps(value).encode("utf-8")


def seal(publication, review):
    receipt = encode(publication)
    review["receipt_sha256"] = sha256(receipt)
    return receipt


def inputs(*, manifest_config=None, index=False, package=PACKAGE):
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
    review = {
        **{key: publication[key] for key in ("image_ref", "source_sha", "run")},
        "qualification": {"image_ref": publication["image_ref"], "image_id": image_id,
                          **db_format, "catalog_fingerprint": schema_format["fingerprint"]},
    }
    return seal(publication, review), raw_manifest, review


class PreflightTests(unittest.TestCase):
    def test_refuses_publications_from_the_legacy_repository(self):
        receipt, manifest, review = inputs(package=LEGACY_PACKAGE)
        with self.assertRaisesRegex(Refusal, "image repository is not allowed"):
            publication_matches_review(receipt, manifest, review)

    def test_accepts_matching_publication_without_mutating_inputs(self):
        original = inputs()
        supplied = copy.deepcopy(original)
        publication_matches_review(*supplied)
        self.assertEqual(original, supplied)

    def test_receipt_pin_is_over_exact_original_bytes(self):
        receipt, manifest, review = inputs()
        for replacement in (receipt + b"\n", encode({**json.loads(receipt), "image_id": digest("7")})):
            with self.assertRaisesRegex(Refusal, "receipt bytes"):
                publication_matches_review(replacement, manifest, review)
        del review["receipt_sha256"]
        with self.assertRaisesRegex(Refusal, "Invalid fields in review"):
            publication_matches_review(receipt, manifest, review)

    def test_binds_manifest_bytes_and_config_to_tested_image(self):
        receipt, manifest, review = inputs()
        with self.assertRaisesRegex(Refusal, "Raw manifest bytes"):
            publication_matches_review(receipt, manifest + b"\n", review)
        with self.assertRaisesRegex(Refusal, "Manifest config digest"):
            publication_matches_review(*inputs(manifest_config=digest("7")))
        with self.assertRaisesRegex(Refusal, "single image manifest"):
            publication_matches_review(*inputs(index=True))

    def test_rejects_mutable_foreign_inconsistent_or_unreviewed_publication(self):
        cases = (
            ("image_ref", f"{PACKAGE}:latest"), ("image_ref", "ghcr.io/other/sync@" + digest("b")),
            ("digest", digest("B")), ("tag", f"{PACKAGE}:sha-{SOURCE}-41-1"),
            ("run", "https://github.com/getsituate/situate/actions/runs/42/attempts/2"),
            ("platform", "linux/arm64"), ("checks", ["cargo test"]),
        )
        for key, value in cases:
            with self.subTest(key=key):
                receipt, manifest, review = inputs()
                publication = {**json.loads(receipt), key: value}
                with self.assertRaisesRegex(Refusal, "publication|Publication"):
                    publication_matches_review(seal(publication, review), manifest, review)
        for key, value in (("source_sha", "2" * 40), ("image_ref", image("2")),
                           ("run", "https://github.com/getsituate/situate/actions/runs/43/attempts/1")):
            with self.subTest(unreviewed=key):
                receipt, manifest, review = inputs()
                review[key] = value
                with self.assertRaisesRegex(Refusal, "reviewed digest, source and run"):
                    publication_matches_review(receipt, manifest, review)

    def test_refuses_duplicate_invalid_and_oversized_json(self):
        for data in (b'{"id":1,"id":2}', b'\xff', b'{}' + b' ' * 65536):
            with self.assertRaises(Refusal):
                parse_json(data)

    def test_verified_image_binds_run_receipt_manifest_and_store_qualification(self):
        receipt, manifest, review = inputs()
        qualified = review["qualification"]
        store = {key: qualified[key] for key in ("postgres_version_num", "schema", "catalog_fingerprint")}
        env = dict(GITHUB_RUN_ID="42", GITHUB_SHA=SOURCE, GITHUB_ACTOR="synthetic", GH_TOKEN="synthetic",
                   BACKEND_IMAGE=review["image_ref"], BACKEND_IMAGE_ID=qualified["image_id"],
                   BACKEND_RECEIPT_SHA256=review["receipt_sha256"], BACKEND_FORMAT=json.dumps(store))
        with patch.object(deploy, "publication", return_value=receipt) as publication, \
                patch.object(deploy, "execute", return_value=manifest):
            self.assertEqual(deploy.verified_image(env), (review, receipt, manifest))
            publication.assert_called_once_with("42")
            for changes in (dict(GITHUB_RUN_ID="43"), dict(BACKEND_RECEIPT_SHA256=digest("f")),
                            dict(BACKEND_IMAGE_ID=digest("b")),
                            dict(BACKEND_FORMAT=json.dumps(dict(store, unexpected=True))),
                            dict(BACKEND_FORMAT=json.dumps(dict(store, catalog_fingerprint="0" * 64)))):
                with self.subTest(changes=changes), self.assertRaises(Refusal):
                    deploy.verified_image(dict(env, **changes))

    def test_requires_exactly_one_main_branch_policy(self):
        environment = dict(name="hosting-production", id=1,
                           deployment_branch_policy=dict(protected_branches=False, custom_branch_policies=True))
        for count, kind, name in [(1, "branch", "main"), (2, "branch", "main"), (1, "tag", "main"),
                                  (1, "branch", "other")]:
            policies = dict(total_count=count, branch_policies=[dict(type=kind, name=name)])
            with patch.object(deploy, "execute", side_effect=[encode(environment), encode(policies)]):
                if (count, kind, name) == (1, "branch", "main"):
                    deploy.main_only("hosting-production")
                else:
                    with self.assertRaises(Refusal):
                        deploy.main_only("hosting-production")
