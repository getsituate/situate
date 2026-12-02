#!/usr/bin/env python3
import argparse
import json
import re
import sys
from pathlib import Path


IMAGE = "ghcr.io/getsituate/situate-sync"
PLATFORM = "linux/amd64"
CHECKS = ["cargo fmt", "cargo clippy", "cargo test", "Docker startup and store reuse"]
HEX_256 = r"[0-9a-f]{64}"
DIGEST = rf"sha256:{HEX_256}"
IMAGE_REF = rf"{re.escape(IMAGE)}@{DIGEST}"
SOURCE_SHA = r"[0-9a-f]{40}"
RUN = r"https://github\.com/getsituate/situate/actions/runs/([1-9][0-9]*)/attempts/1"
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


def schema(value, name):
    fields(value, name, "version", "fingerprint")
    require(type(value["version"]) is int and value["version"] > 0
            and matches(value["fingerprint"], HEX_256), f"Invalid schema in {name}.")


def deployment(value, name, expected_target):
    fields(value, name, "target", "image_ref", "schema")
    target(value["target"], name)
    require(value["target"] == expected_target, f"Target binding does not match in {name}.")
    require(matches(value["image_ref"], IMAGE_REF), f"Invalid image reference in {name}.")
    schema(value["schema"], name)


def target(value, name):
    ids = ("server_id", "volume_id", "pg_system_id", "database_oid")
    fields(value, name, "project_id", "host_key_sha256", "platform", *ids)
    require(matches(value["project_id"], r"[A-Za-z0-9][A-Za-z0-9_.-]*")
            and matches(value["host_key_sha256"], DIGEST)
            and value["platform"] == PLATFORM
            and all(matches(value[key], r"[1-9][0-9]*") for key in ids),
            f"Invalid target binding in {name}.")


def publication_matches_review(publication, review):
    fields(publication, "publication record", "source_sha", "platform", "image_id",
           "digest", "image_ref", "tag", "run", "checks")
    fields(review, "review", "image_ref", "source_sha", "run", "schema")
    require(matches(publication["source_sha"], SOURCE_SHA)
            and matches(publication["digest"], DIGEST)
            and matches(publication["image_id"], DIGEST)
            and publication["platform"] == PLATFORM
            and publication["checks"] == CHECKS
            and matches(publication["run"], RUN), "Invalid sync image publication record.")
    run_id = re.fullmatch(RUN, publication["run"])[1]
    require(publication["tag"] == f"{IMAGE}:sha-{publication['source_sha']}-{run_id}-1"
            and publication["image_ref"] == f"{IMAGE}@{publication['digest']}",
            "Publication tag, run, source or digest disagree.")
    require(all(review[key] == publication[key] for key in ("image_ref", "source_sha", "run")),
            "Publication does not match the reviewed digest, source and run.")
    schema(review["schema"], "review")


def check(publication, evidence):
    """Raise Refusal unless supplied evidence describes a matching image-only change."""
    fields(evidence, "preflight input", "action", "review", "target", "live", "current", "previous")
    action, review, live = (evidence[key] for key in ("action", "review", "live"))
    current, previous = evidence["current"], evidence["previous"]
    require(action in ("rollout", "rollback"), "Expected rollout or rollback.")
    fields(live, "live observation", "target", "image_ref", "schema", "operation")
    require(live["operation"] == "settled", "Reconcile the unresolved operation before continuing.")
    target(evidence["target"], "reviewed target")
    target(live["target"], "live observation")
    require(evidence["target"] == live["target"], "Live target does not match the reviewed host and store.")
    publication_matches_review(publication, review)
    deployment(current, "current deployment", evidence["target"])
    if previous is not None:
        deployment(previous, "previous deployment", evidence["target"])
        require(previous["image_ref"] != current["image_ref"], "Current and previous digests are identical.")
    require(live["image_ref"] == current["image_ref"], "Running digest does not match the settled deployment.")
    schema(live["schema"], "live observation")
    require(live["schema"] == current["schema"], "Live schema does not match the settled deployment.")
    candidate = review["image_ref"]
    require(candidate != current["image_ref"], "The reviewed image is already running.")
    selects_previous = previous is not None and candidate == previous["image_ref"]
    if action == "rollback":
        require(selects_previous, "Rollback requires the recorded previous digest.")
        require(previous["schema"] == live["schema"], "Previous deployment does not match the live schema.")
    else:
        require(not selects_previous, "Use rollback to select the previous digest.")
    require(review["schema"] == live["schema"], "Reviewed image does not match the live schema.")


def unique_fields(pairs):
    value = dict(pairs)
    require(len(value) == len(pairs), "Duplicate field in JSON input.")
    return value


def load_json(path):
    try:
        with path.open("rb") as file:
            data = file.read(MAX_JSON_BYTES + 1)
    except OSError:
        raise Refusal("Could not read the JSON input file.") from None
    require(len(data) <= MAX_JSON_BYTES, "JSON input exceeds 64 KiB.")
    try:
        return json.loads(data.decode("utf-8"), object_pairs_hook=unique_fields)
    except Refusal:
        raise
    except (ValueError, RecursionError):
        raise Refusal("Invalid UTF-8 JSON input.") from None


def main():
    parser = argparse.ArgumentParser(description="Compare local sync rollout evidence without deploying.")
    parser.add_argument("publication", type=Path, help="sync-image-provenance.json from the publication run")
    parser.add_argument("evidence", type=Path, help="reviewed target and live deployment evidence")
    args = parser.parse_args()
    try:
        check(load_json(args.publication), load_json(args.evidence))
    except Refusal as error:
        parser.exit(1, f"Preflight refused: {error}\n")
    print("Offline input checks passed.")


if __name__ == "__main__":
    main()
