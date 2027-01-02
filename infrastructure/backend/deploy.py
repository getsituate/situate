"""Verify backend image publication evidence and protected deployment policies."""

import base64
import io
import json
import os
from pathlib import Path
import subprocess
import tempfile
import zipfile

import preflight as pf


REPO = "getsituate/situate"


def execute(*command, github=False, docker_config=None):
    env = {"PATH": os.environ["PATH"], "HOME": os.environ["HOME"]}
    if docker_config:
        env["DOCKER_CONFIG"] = docker_config
    if github:
        env["GH_TOKEN"] = os.environ["GH_TOKEN"]
    try:
        return subprocess.run(command, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                              check=True, env=env, timeout=90).stdout
    except (OSError, subprocess.SubprocessError):
        raise pf.Refusal(f"{command[0]} failed. Inspect the operation before retrying.") from None


def api(path):
    return json.loads(execute("gh", "api", "--hostname", "github.com", f"repos/{REPO}/{path}", github=True))


def main_only(name):
    environment = api("environments/" + name)
    policies = api(f"environments/{name}/deployment-branch-policies")
    pf.require(environment["name"] == name and pf.positive_int(environment["id"])
               and environment["deployment_branch_policy"] ==
               {"protected_branches": False, "custom_branch_policies": True}
               and policies["total_count"] == 1 and
               [(p["type"], p["name"]) for p in policies["branch_policies"]] == [("branch", "main")],
               "Expected a main-only environment.")


def publication(run_id):
    artifacts = api(f"actions/runs/{run_id}/artifacts")
    artifact, = [a for a in artifacts["artifacts"] if a["name"] == f"backend-image-provenance-{run_id}-1"]
    pf.require(not artifact["expired"] and pf.positive_int(artifact["id"])
               and artifact["size_in_bytes"] <= pf.MAX_JSON_BYTES, "Invalid publication artifact.")
    archive = execute("gh", "api", "--hostname", "github.com",
                      f"repos/{REPO}/actions/artifacts/{artifact['id']}/zip", github=True)
    with zipfile.ZipFile(io.BytesIO(archive)) as bundle:
        entry, = bundle.infolist()
        pf.require(entry.filename == "backend-image-provenance.json" and entry.file_size <= pf.MAX_JSON_BYTES,
                   "Unexpected receipt archive.")
        return bundle.read(entry)


def evidence(env):
    run_id = env["GITHUB_RUN_ID"]
    review = dict(run=f"https://github.com/{REPO}/actions/runs/{run_id}/attempts/1",
                  image_ref=env["BACKEND_IMAGE"], source_sha=env["GITHUB_SHA"],
                  receipt_sha256=env["BACKEND_RECEIPT_SHA256"],
                  qualification=dict(image_ref=env["BACKEND_IMAGE"], image_id=env["BACKEND_IMAGE_ID"],
                                     **pf.parse_json(env["BACKEND_FORMAT"].encode())))
    pf.require(pf.matches(review["image_ref"], pf.IMAGE_REF), "Unexpected registry reference.")
    pf.fields(review["qualification"], "qualification", "image_ref", "image_id", "postgres_version_num",
              "schema", "catalog_fingerprint")
    pf.observed_format(review["qualification"], "qualification")
    receipt = publication(run_id)
    pf.require(pf.sha256(receipt) == review["receipt_sha256"], "Unexpected publication receipt.")
    return review, receipt


def verified_image(env):
    review, receipt = evidence(env)
    with tempfile.TemporaryDirectory() as directory:
        auth = base64.b64encode(f"{env['GITHUB_ACTOR']}:{env['GH_TOKEN']}".encode()).decode()
        (Path(directory) / "config.json").write_text(json.dumps({"auths": {"ghcr.io": {"auth": auth}}}))
        manifest = execute("docker", "buildx", "imagetools", "inspect", "--raw", review["image_ref"],
                           docker_config=directory)
    image_id = pf.publication_matches_review(receipt, manifest, review)
    pf.require(image_id == review["qualification"]["image_id"], "Unexpected qualification image.")
    return review, receipt, manifest
