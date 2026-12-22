"""Select and deliver a tested backend image from protected main."""

import base64
import hashlib
import io
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import zipfile

import preflight as pf


REPO = "getsituate/situate"
DEPLOY = ".github/workflows/deploy-backend.yml"
IMAGE_INPUTS = ("Dockerfile", ".dockerignore", "Cargo.toml", "Cargo.lock", "src",
                "LICENSE", "image-notices.sh", "sync-protocol/Cargo.toml", "sync-protocol/src")


def execute(*command, data=None, github=False, docker_config=None):
    env = {"PATH": os.environ["PATH"], "HOME": os.environ["HOME"]}
    if docker_config:
        env["DOCKER_CONFIG"] = docker_config
    if github:
        env["GH_TOKEN"] = os.environ["GH_TOKEN"]
    try:
        return subprocess.run(command, input=data, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                              check=True, env=env, timeout=1200 if data else 90).stdout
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


def authenticate(env):
    event, action = env["GITHUB_EVENT_NAME"], env["BACKEND_ACTION"]
    pf.require(env["GITHUB_REPOSITORY"] == REPO and env["GITHUB_REF"] == "refs/heads/main"
               and env["GITHUB_WORKFLOW_REF"] == f"{REPO}/{DEPLOY}@refs/heads/main"
               and env["GITHUB_SERVER_URL"] == "https://github.com"
               and pf.matches(env["GITHUB_SHA"], pf.SOURCE_SHA)
               and pf.matches(env["GITHUB_RUN_ID"], pf.DECIMAL_ID)
               and env["GITHUB_RUN_ATTEMPT"] == "1"
               and ((event == "push" and action == "rollout") or
                    (event == "workflow_dispatch" and action in ("bootstrap", "rollout", "rollback"))),
               "Unexpected backend delivery event.")
    main_only("backend-production")
    main = api("branches/main")
    pf.require(main["protected"] is True and main["commit"]["sha"] == env["GITHUB_SHA"]
               and execute("git", "rev-parse", "HEAD").decode().strip() == env["GITHUB_SHA"],
               "Deployment must run at the current protected main revision.")


def image_inputs(revision):
    pf.require(pf.matches(revision, pf.SOURCE_SHA), "Missing delivery revision.")
    tree = execute("git", "ls-tree", "-r", "--end-of-options", revision + ":services/backend", "--",
                   *IMAGE_INPUTS)
    pf.require(tree, "Cannot identify backend image inputs.")
    return tree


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


def send(request, host_ca, identity):
    pf.require(pf.matches(host_ca, r"ssh-ed25519 [A-Za-z0-9+/]{68}"), "Invalid SSH host CA.")
    data = json.dumps(request).encode()
    pf.require(len(data) <= pf.MAX_JSON_BYTES, "Deployment evidence exceeds the receiver limit.")
    with tempfile.TemporaryDirectory() as directory:
        key, hosts = Path(directory) / "key", Path(directory) / "known_hosts"
        key.write_text(identity.strip() + "\n")
        key.chmod(0o600)
        hosts.write_text("@cert-authority getsituate.com " + host_ca + "\n")
        return execute("ssh", "-T", "-F", "/dev/null", "-o", "BatchMode=yes", "-o", "IdentitiesOnly=yes",
                       "-o", "StrictHostKeyChecking=yes", "-o", "GlobalKnownHostsFile=/dev/null",
                       "-o", f"UserKnownHostsFile={hosts}", "-o", "ConnectTimeout=10",
                       "-i", str(key), "situate-rollout@getsituate.com", "deploy", data=data)


def inspect(env):
    action = env["BACKEND_ACTION"]
    status = pf.parse_json(send({"inspect": action}, env["BACKEND_HOST_CA"].strip(), env["BACKEND_DEPLOY_KEY"]))
    target = status["target"]
    pinned = pf.parse_json(env["BACKEND_TARGET"].encode())
    if action == "bootstrap":
        pf.fields(status, "prepared state", "target")
        pf.require(target == pinned, "Unexpected bootstrap target.")
    else:
        pf.target(pinned)
        pf.target(target)
        # Hosting replaces the VM and its certified SSH key, never the authoritative store.
        stable = pinned.keys() - {"server_id", "host_key_sha256"}
        pf.require(all(target[k] == pinned[k] for k in stable), "Unexpected backend store or route.")
        pf.require(pf.matches(status["image"], pf.IMAGE_REF), "Unexpected installed image.")
    pf.require(target["volume_id"] == env["BACKEND_VOLUME_ID"], "Backend volume mismatch.")
    return status


def plan(env, status):
    action = env["BACKEND_ACTION"]
    if action == "rollback":
        pf.require(status["previous"], "No previous publication available.")
    if status.get("paused") is True:
        pf.require(action == "rollout", "Expected an active installation.")
        print("Backend delivery is paused while the service is stopped.")
        needed = False
    else:
        needed = action != "rollout" or image_inputs(status["revision"]) != image_inputs(env["GITHUB_SHA"])
        if not needed:
            print("The installed backend already covers the current image inputs.")
    return dict(needed=str(needed).lower(), image=status.get("image", ""),
                server=hashlib.sha256(status["target"]["server_id"].encode()).hexdigest(),
                state=pf.predecessor_hash(status))


def evidence(env, status):
    if env["BACKEND_ACTION"] == "rollback":
        review = status["previous"]
        match = re.fullmatch(pf.RUN, review["run"])
        pf.require(match, "Missing predecessor run.")
        run_id = match[1]
        run = api(f"actions/runs/{run_id}")
        pf.require(run["path"] == DEPLOY and run["event"] in ("push", "workflow_dispatch")
                   and run["head_branch"] == "main" and run["head_sha"] == review["source_sha"]
                   and run["head_repository"]["full_name"] == REPO and run["run_attempt"] == 1
                   and run["status"] == "completed" and run["conclusion"] == "success",
                   "Unexpected predecessor run.")
    else:
        run_id = env["GITHUB_RUN_ID"]
        review = dict(run=f"https://github.com/{REPO}/actions/runs/{run_id}/attempts/1",
                      image_ref=env["BACKEND_IMAGE"], source_sha=env["GITHUB_SHA"],
                      receipt_sha256=env["BACKEND_RECEIPT_SHA256"],
                      qualification=dict(image_ref=env["BACKEND_IMAGE"], image_id=env["BACKEND_IMAGE_ID"],
                                         **pf.parse_json(env["BACKEND_FORMAT"].encode())))
    pf.require(pf.matches(review["image_ref"], pf.IMAGE_REF), "Unexpected registry reference.")
    pf.observed_format(review["qualification"], "qualification")
    receipt = publication(run_id)
    pf.require(pf.sha256(receipt) == review["receipt_sha256"], "Unexpected publication receipt.")
    return review, receipt


def deploy(env, status):
    pf.require(pf.predecessor_hash(status) == env["BACKEND_STATE"], "Deployment changed since selection.")
    action = env["BACKEND_ACTION"]
    token = None
    if action != "rollback" and env.get("BACKEND_POSTHOG_ENABLED") == "true":
        token = env.get("SITUATE_POSTHOG_TOKEN")
        pf.require(pf.matches(token, pf.POSTHOG_TOKEN), "Expected a public PostHog project token.")
    review, receipt = evidence(env, status)
    with tempfile.TemporaryDirectory() as directory:
        auth = base64.b64encode(f"{env['GITHUB_ACTOR']}:{env['GH_TOKEN']}".encode()).decode()
        (Path(directory) / "config.json").write_text(json.dumps({"auths": {"ghcr.io": {"auth": auth}}}))
        manifest = execute("docker", "buildx", "imagetools", "inspect", "--raw", review["image_ref"],
                           docker_config=directory)
    image_id = pf.publication_matches_review(receipt, manifest, review, action)
    pf.require(image_id == review["qualification"]["image_id"], "Unexpected qualification image.")
    authenticate(env)
    send(dict(action=action, review=review, target=status["target"], expected=status, posthog_token=token,
              revision=env["GITHUB_SHA"], receipt=base64.b64encode(receipt).decode(),
              manifest=base64.b64encode(manifest).decode()),
         env["BACKEND_HOST_CA"].strip(), env["BACKEND_DEPLOY_KEY"])


def main(args, env):
    pf.require(args in (["plan"], ["deploy"]), "Expected plan or deploy.")
    authenticate(env)
    status = inspect(env)
    if args == ["plan"]:
        outputs = plan(env, status)
        with open(env["GITHUB_OUTPUT"], "a") as out:
            for name, value in outputs.items():
                print(f"{name}={value}", file=out)
    else:
        deploy(env, status)


if __name__ == "__main__":
    try:
        main(sys.argv[1:], os.environ)
    except pf.Refusal as error:
        sys.exit(str(error))
    except Exception:
        sys.exit("Backend deployment could not be verified. Inspect the run and host journal.")
