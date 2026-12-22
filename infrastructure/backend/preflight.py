#!/usr/bin/env python3
import argparse
import hashlib
import json
from pathlib import Path
import re


IMAGE = "ghcr.io/getsituate/situate-backend"
LEGACY_IMAGE = "ghcr.io/getsituate/situate-sync"
PLATFORM = "linux/amd64"
MANIFEST_TYPES = (
    "application/vnd.docker.distribution.manifest.v2+json",
    "application/vnd.oci.image.manifest.v1+json",
)
CHECKS = ["cargo fmt", "cargo clippy", "cargo test", "Docker startup and store reuse"]
HEX_256 = r"[0-9a-f]{64}"
DIGEST = rf"sha256:{HEX_256}"
IMAGE_REF = rf"{re.escape(IMAGE)}@{DIGEST}"
DEPLOYED_IMAGE_REF = rf"(?:{re.escape(IMAGE)}|{re.escape(LEGACY_IMAGE)})@{DIGEST}"
SOURCE_SHA = r"[0-9a-f]{40}"
RUN = r"https://github\.com/getsituate/situate/actions/runs/([1-9][0-9]*)/attempts/1"
ID = r"[A-Za-z0-9][A-Za-z0-9_.-]*"
DECIMAL_ID = r"[1-9][0-9]*"
COMPOSE_PROJECT = r"[a-z0-9][a-z0-9_-]*"
HOST = ("project_id", "server_id", "host_key_sha256", "platform")
COMPOSE = ("compose_project", "compose_service")
STORE = ("volume_id", "storage_mount", "pg_system_id", "database_oid")
INGRESS = ("ingress_scope_sha256",)
MAX_JSON_BYTES = 64 * 1024
POSTHOG_TOKEN = r"phc_[A-Za-z0-9]{20,200}"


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


def deployment(value, name, expected_target):
    fields(value, name, "target", "image_ref", "schema", "postgres_version_num",
           "container_id", "image_id", "journal_generation")
    require(value["target"] == expected_target, f"Target binding does not match in {name}.")
    require(matches(value["image_ref"], DEPLOYED_IMAGE_REF) and matches(value["image_id"], DIGEST)
            and matches(value["container_id"], HEX_256), f"Invalid container or image in {name}.")
    require(matches(value["journal_generation"], ID), f"Invalid journal generation in {name}.")
    require(positive_int(value["postgres_version_num"]), f"Invalid PostgreSQL version in {name}.")
    schema(value["schema"], name)
    return value["postgres_version_num"], value["schema"]


def mount_path(value):
    return (matches(value, r"(?:/[A-Za-z0-9_.-]+)+")
            and not any(part in (".", "..") for part in value.split("/")))


def target(value):
    fields(value, "reviewed target", *HOST, *COMPOSE, *STORE, *INGRESS)
    require(matches(value["project_id"], ID)
            and matches(value["host_key_sha256"], DIGEST)
            and value["platform"] == PLATFORM
            and matches(value["compose_project"], COMPOSE_PROJECT)
            and matches(value["compose_service"], ID)
            and mount_path(value["storage_mount"])
            and matches(value["ingress_scope_sha256"], DIGEST)
            and all(matches(value[key], DECIMAL_ID)
                    for key in ("server_id", "volume_id", "pg_system_id", "database_oid")),
            "Invalid reviewed target binding.")


def sha256(data):
    return "sha256:" + hashlib.sha256(data).hexdigest()


def predecessor_hash(record):
    if record is None:
        return None
    encoded = json.dumps(record, sort_keys=True, ensure_ascii=True, separators=(",", ":"))
    return sha256(encoded.encode("ascii"))


def publication_matches_review(receipt_bytes, manifest_bytes, review, action):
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
    allowed_ref = DEPLOYED_IMAGE_REF if action == "rollback" else IMAGE_REF
    require(matches(publication["image_ref"], allowed_ref),
            "The publication image repository is not allowed for this action.")
    repository = publication["image_ref"].split("@", 1)[0]
    run_id = re.fullmatch(RUN, publication["run"])[1]
    require(publication["tag"] == f"{repository}:sha-{publication['source_sha']}-{run_id}-1"
            and publication["image_ref"] == f"{repository}@{publication['digest']}",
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


def live_observation(live, expected_target, fence):
    fields(live, "live observation", "host", "container", "store", "ingress", "journal")
    host, container, store, ingress, journal = (
        live[key] for key in ("host", "container", "store", "ingress", "journal")
    )
    fields(host, "host observation", "fence", *HOST)
    fields(container, "container observation", "fence", *COMPOSE, "container_id", "image_id", "image_ref")
    fields(store, "store observation", "fence", *STORE, "container_id", "postgres_version_num",
           "schema", "catalog_fingerprint")
    fields(ingress, "ingress observation", "fence", *INGRESS, "container_id")
    fields(journal, "journal observation", "fence", "operation", "previous_sha256", "older_image_refs")
    require(all(section["fence"] == fence for section in live.values()),
            "Live observations do not share the deployment fence and journal generation.")
    require(journal["operation"] == "settled", "Reconcile the unresolved operation before continuing.")
    for observation, binding in ((host, HOST), (container, COMPOSE), (store, STORE), (ingress, INGRESS)):
        require(all(observation[key] == expected_target[key] for key in binding),
                "Live target does not match the reviewed host, Compose service, store and ingress.")
    require(matches(container["container_id"], HEX_256)
            and store["container_id"] == ingress["container_id"] == container["container_id"],
            "Store and ingress observations do not bind to the running container.")
    older = journal["older_image_refs"]
    require(isinstance(older, list) and all(matches(ref, DEPLOYED_IMAGE_REF) for ref in older),
            "Invalid older image references in journal observation.")
    return observed_format(store, "live store")


def image_digest(ref):
    return ref.split("@", 1)[1]


def check(receipt_bytes, manifest_bytes, evidence):
    """Compare local bytes and evidence without authenticating or acting on them."""
    fields(evidence, "preflight input", "action", "review", "target", "fence", "live", "current", "previous")
    action, review, live = (evidence[key] for key in ("action", "review", "live"))
    current, previous, fence = (evidence[key] for key in ("current", "previous", "fence"))
    require(action in ("rollout", "rollback"), "Expected rollout or rollback.")
    fields(fence, "deployment fence", "observation_id", "journal_generation")
    require(all(matches(value, ID) for value in fence.values()), "Invalid deployment fence.")
    expected_target = evidence["target"]
    target(expected_target)
    live_format = live_observation(live, expected_target, fence)
    tested_image_id = publication_matches_review(receipt_bytes, manifest_bytes, review, action)
    current_format = deployment(current, "current deployment", expected_target)
    require(current["journal_generation"] == fence["journal_generation"],
            "The current deployment does not match the observed journal generation.")
    require(all(live["container"][key] == current[key] for key in ("container_id", "image_id", "image_ref")),
            "Running container, image ID or digest does not match the settled deployment.")
    require(live_format == current_format, "Live PostgreSQL version or schema does not match the settled deployment.")
    if previous is not None:
        previous_format = deployment(previous, "previous deployment", expected_target)
        require(image_digest(previous["image_ref"]) != image_digest(current["image_ref"]),
                "Current and previous digests are identical.")
    journal = live["journal"]
    require(journal["previous_sha256"] == predecessor_hash(previous),
            "Supplied predecessor does not match the fenced journal record.")
    candidate = review["image_ref"]
    require(image_digest(candidate) != image_digest(current["image_ref"]),
            "The reviewed image is already running.")
    selects_previous = previous is not None and candidate == previous["image_ref"]
    if action == "rollback":
        require(selects_previous, "Rollback requires the recorded previous digest.")
        require(tested_image_id == previous["image_id"] and previous_format == live_format,
                "Previous deployment image or store format does not match the reviewed image and live store.")
    else:
        require(previous is None or image_digest(candidate) != image_digest(previous["image_ref"]),
                "Use rollback to select the previous digest.")
        require(not any(image_digest(candidate) == image_digest(ref) for ref in journal["older_image_refs"]),
                "An older deployment is not eligible for rollout or planned rollback.")
    qualification = review["qualification"]
    fields(qualification, "qualification", "image_ref", "image_id", "postgres_version_num", "schema",
           "catalog_fingerprint")
    require(qualification["image_ref"] == candidate and qualification["image_id"] == tested_image_id,
            "Qualification does not match the exact reviewed manifest and tested image ID.")
    require(observed_format(qualification, "qualification") == live_format,
            "Qualification does not match the live PostgreSQL version and schema.")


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


def read_bytes(path):
    try:
        with path.open("rb") as file:
            data = file.read(MAX_JSON_BYTES + 1)
    except OSError:
        raise Refusal("Could not read the JSON input file.") from None
    require(len(data) <= MAX_JSON_BYTES, "JSON input exceeds 64 KiB.")
    return data


def main():
    parser = argparse.ArgumentParser(description="Compare local backend rollout evidence without deploying.")
    parser.add_argument("publication", type=Path, help="backend-image-provenance.json from the publication run")
    parser.add_argument("manifest", type=Path, help="original registry manifest bytes for the reviewed digest")
    parser.add_argument("evidence", type=Path, help="reviewed target and live deployment evidence")
    args = parser.parse_args()
    try:
        check(read_bytes(args.publication), read_bytes(args.manifest), parse_json(read_bytes(args.evidence)))
    except Refusal as error:
        parser.exit(1, f"Preflight refused: {error}\n")
    print("Offline input checks passed.")


if __name__ == "__main__":
    main()
