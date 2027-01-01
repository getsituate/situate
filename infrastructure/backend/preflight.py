"""Validate backend publication records and PostgreSQL store observations."""

import hashlib
import json
import re


IMAGE = "ghcr.io/getsituate/situate-backend"
PLATFORM = "linux/amd64"
MANIFEST_TYPES = (
    "application/vnd.docker.distribution.manifest.v2+json",
    "application/vnd.oci.image.manifest.v1+json",
)
CHECKS = ["cargo fmt", "cargo clippy", "cargo test", "Docker startup and store reuse"]
HEX_256 = r"[0-9a-f]{64}"
DIGEST = rf"sha256:{HEX_256}"
IMAGE_REF = rf"{re.escape(IMAGE)}@{DIGEST}"
SOURCE_SHA = r"[0-9a-f]{40}"
RUN = r"https://github\.com/getsituate/situate/actions/runs/([1-9][0-9]*)/attempts/1"
DECIMAL_ID = r"[1-9][0-9]*"
MAX_JSON_BYTES = 64 * 1024


class Refusal(ValueError):
    pass


def require(condition, reason):
    if not condition:
        raise Refusal(reason)


def fields(value, name, *expected):
    require(isinstance(value, dict) and value.keys() == set(expected),
            f"Invalid fields in {name}.")


def matches(value, pattern):
    return isinstance(value, str) and re.fullmatch(pattern, value) is not None


def positive_int(value):
    return type(value) is int and value > 0


def schema(value, name):
    fields(value, name, "version", "fingerprint")
    require(positive_int(value["version"]) and matches(value["fingerprint"], HEX_256),
            f"Invalid schema in {name}.")


def observed_format(value, name):
    schema(value["schema"], name)
    require(value["catalog_fingerprint"] == value["schema"]["fingerprint"],
            f"Catalog does not match the store marker in {name}.")
    require(positive_int(value["postgres_version_num"]), f"Invalid PostgreSQL version in {name}.")
    return value["postgres_version_num"], value["schema"]


def sha256(data):
    return "sha256:" + hashlib.sha256(data).hexdigest()


def publication_matches_review(receipt_bytes, manifest_bytes, review):
    fields(review, "review", "image_ref", "source_sha", "run", "receipt_sha256", "qualification")
    require(review["receipt_sha256"] == sha256(receipt_bytes),
            "Publication receipt bytes do not match the reviewed SHA-256.")
    publication = parse_json(receipt_bytes)
    fields(publication, "publication record", "source_sha", "platform", "image_id",
           "digest", "image_ref", "tag", "run", "checks")
    require(matches(publication["source_sha"], SOURCE_SHA)
            and matches(publication["digest"], DIGEST)
            and matches(publication["image_id"], DIGEST)
            and publication["platform"] == PLATFORM
            and publication["checks"] == CHECKS
            and matches(publication["run"], RUN), "Invalid backend image publication record.")
    require(matches(publication["image_ref"], IMAGE_REF), "The publication image repository is not allowed.")
    run_id = re.fullmatch(RUN, publication["run"])[1]
    require(publication["tag"] == f"{IMAGE}:sha-{publication['source_sha']}-{run_id}-1"
            and publication["image_ref"] == f"{IMAGE}@{publication['digest']}",
            "Publication tag, run, source or digest disagree.")
    require(all(review[key] == publication[key] for key in ("image_ref", "source_sha", "run")),
            "Publication does not match the reviewed digest, source and run.")
    require(sha256(manifest_bytes) == publication["digest"],
            "Raw manifest bytes do not match the reviewed image digest.")
    manifest = parse_json(manifest_bytes)
    require(isinstance(manifest, dict) and type(manifest.get("schemaVersion")) is int
            and manifest["schemaVersion"] == 2 and "manifests" not in manifest
            and ("mediaType" not in manifest or manifest["mediaType"] in MANIFEST_TYPES)
            and isinstance(manifest.get("layers"), list) and manifest["layers"]
            and isinstance(manifest.get("config"), dict), "Expected a single image manifest.")
    require(manifest["config"].get("digest") == publication["image_id"],
            "Manifest config digest does not match the tested image ID.")
    return publication["image_id"]


def image_digest(ref):
    return ref.split("@", 1)[1]


def unique_fields(pairs):
    value = dict(pairs)
    require(len(value) == len(pairs), "Duplicate field in JSON input.")
    return value


def parse_json(data):
    require(len(data) <= MAX_JSON_BYTES, "JSON input exceeds 64 KiB.")
    try:
        return json.loads(data.decode("utf-8"), object_pairs_hook=unique_fields)
    except Refusal:
        raise
    except (ValueError, RecursionError):
        raise Refusal("Invalid UTF-8 JSON input.") from None
