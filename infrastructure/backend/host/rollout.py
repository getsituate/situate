"""Fenced transitions. An interrupted write always needs operator reconciliation."""

import base64
import fcntl
import hashlib
import json
import os
from pathlib import Path
import secrets
import shutil
import time

import preflight as pf
from . import runtime as rt


HOSTED_OWNER = (65532, 65532)
JOURNAL = rt.ROOT / "deployment.json"
OPEN = rt.GATE / "admitted"
VOLUME = Path("/etc/situate/backend-volume")
TIMER = "situate-backup.timer"
MONITOR = "situate-backend-health.timer"
SUCCESS = Path("/var/lib/situate-backup/last-success")
DB_IDS = ("pg_system_id", "database_oid")
FORMAT = ("postgres_version_num", "schema", "catalog_fingerprint")


def take(value, keys):
    return {key: value[key] for key in keys}


def save(state, operation):
    state["operation"] = operation
    rt.write(JOURNAL, json.dumps(state, sort_keys=True).encode())


def read(*operations):
    state = json.loads(JOURNAL.read_bytes(), object_pairs_hook=pf.unique_fields)
    pf.require(state["operation"] in operations, "Unexpected journal state; inspect before proceeding.")
    return state


def close():
    (rt.GATE / "public").unlink(missing_ok=True)
    OPEN.unlink(missing_ok=True)


def publish(state):
    public = state.get("public") is True
    if public:
        rt.public_probe("503")
    save(state, "settled")
    rt.write(OPEN, b"ready\n", 0o644)
    if public:
        try:
            rt.write(rt.GATE / "public", b"ready\n", 0o644)
            rt.public_probe("401")
        except Exception:
            close()
            raise


def check_admission(state):
    public = state.get("public") is True
    pf.require(OPEN.is_file() and (rt.GATE / "public").exists() == public,
               "Backend admission is closed or inconsistent.")
    if public:
        rt.public_probe("401")


def open_public(volume):
    state = check(volume)
    pf.require(state["operation"] == "settled" and "public" not in state,
               "Expected a running backend awaiting its first public activation.")
    monitor()
    state["public"] = True
    publish(state)


def install_access(volume):
    rt.GATE.mkdir(mode=0o700, exist_ok=True)
    VOLUME.parent.mkdir(mode=0o700, exist_ok=True)
    for name in ("rollout", "sync"):
        key = (rt.PRIVATE / f"{name}.pub").read_text().strip()
        pf.require(pf.matches(key, r"ssh-ed25519 [A-Za-z0-9+/]{68}"), "Invalid SSH public key.")
        rt.write(Path(f"/etc/ssh/situate-{name}.pub"), (key + "\n").encode(), 0o644)
    rt.write(VOLUME, volume.encode())


def configure_backup(namespace):
    data = (rt.PRIVATE / "backup.env").read_bytes()
    rt.write(VOLUME.parent / "backup.env", data + (
        f"\nBACKUP_NAMESPACE={namespace}\nBACKUP_COMPOSE_PROJECT={rt.PROJECT}\n").encode())
    rt.write(VOLUME.parent / "backup-alert.env", (rt.PRIVATE / "backup-alert.env").read_bytes())
    if not SUCCESS.exists():
        rt.run("systemctl", "start", "--no-block", "situate-backup.service")
    rt.run("systemctl", "enable", "--now", TIMER, MONITOR)


def monitor():
    volume = VOLUME.read_text()
    rt.mounted(volume)
    state = read("settled", "stopped")
    if state["operation"] == "stopped":
        check_stopped(state, rt.binding(volume))
    else:
        check_admission(state)
        rt.Stack(state["current"]).ready()
    pf.require(shutil.disk_usage(rt.ROOT).free >= 2_000_000_000, "Database storage reserve is low.")
    usage = rt.sql(rt.container("postgres")["Id"], """
        SELECT ciphertext_bytes < 0.9 * 8589934592 AND NOT EXISTS (
            SELECT 1 FROM sync.workspaces JOIN sync.encrypted_objects USING (copy_id)
            WHERE unit IS NOT NULL GROUP BY account_id
            HAVING sum(byte_length) >= 0.9 * service_state.account_bytes)
        FROM public.service_state WHERE id = 1
    """)
    pf.require(usage == "t", "An account or the store reached 90 percent of its quota.")
    rt.run("systemctl", "is-active", TIMER)
    pf.require(SUCCESS.exists() and 0 <= time.time() - SUCCESS.stat().st_mtime < 26 * 3600,
               "No verified backup within 26 hours.")


def prepare(volume):
    target = rt.binding(volume)
    pf.require(not VOLUME.exists() and {p.name for p in rt.ROOT.iterdir()} <= {"private", "lost+found"}
               and rt.PRIVATE.is_dir() and not rt.PRIVATE.is_symlink()
               and rt.PRIVATE.stat().st_uid == 0 and rt.PRIVATE.stat().st_mode & 0o777 == 0o700,
               "Prepare only a new mounted backend volume.")
    for name in ("hosted.json", "backup.env", "backup-alert.env", "sync.pub", "rollout.pub", "project-id"):
        path = rt.PRIVATE / name
        pf.require(path.is_file() and not path.is_symlink() and path.stat().st_size > 0
                   and path.stat().st_uid == 0 and not path.stat().st_mode & 0o077,
                   "Missing or unsafe private backend inputs.")
    pf.require((rt.PRIVATE / "sync.pub").read_bytes().strip() != (rt.PRIVATE / "rollout.pub").read_bytes().strip(),
               "Tunnel and rollout keys must differ.")
    hosted = rt.PRIVATE / "hosted.json"
    settings = pf.parse_json(hosted.read_bytes())
    pf.require(settings["trusted_peer"] == rt.GATEWAY_IP and settings.get("allowed_emails") == "all",
               "Expected the trusted gateway and open email registration.")
    rt.runtime_keys()
    os.chown(hosted, *HOSTED_OWNER)
    hosted.chmod(0o400)
    for directory in ("tls", "postgres"):
        (rt.ROOT / directory).mkdir(mode=0o700)
    save({"target": target, "previous": None, "older": []}, "prepared")
    install_access(volume)
    print(json.dumps(target))


def live(state, target):
    current = state["current"]
    cid, db = rt.Stack(current).observe()
    bound = {**target, **take(db, DB_IDS)}
    pf.require(bound == current["target"] and cid == current["container_id"]
               and db["namespace"] == state["namespace"] and
               pf.observed_format(db, "running database") == pf.deployment(current, "current", bound)
               and pf.sha256(rt.CA.read_bytes()) == state["ca_sha256"],
               "Running backend differs from the settled journal.")
    return cid, db, bound


def check_stopped(state, target):
    pf.require(not OPEN.exists() and not (rt.GATE / "public").exists(), "Stopped backend admission must be closed.")
    db = rt.stopped_store()
    current = state["current"]
    bound = {**target, **take(db, DB_IDS)}
    pf.require(db["namespace"] == state["namespace"] and pf.sha256(rt.CA.read_bytes()) == state["ca_sha256"]
               and pf.observed_format(db, "stopped store") == pf.deployment(current, "current", bound),
               "Stopped backend differs from the journal.")


def check(volume):
    state = read("settled", "stopped")
    target = rt.binding(volume)
    if state["operation"] == "stopped":
        check_stopped(state, target)
    else:
        check_admission(state)
        live(state, target)
    for timer in (TIMER, MONITOR):
        rt.run("systemctl", "is-active", timer)
    return state


def description(state):
    if state["operation"] == "prepared":
        return {"target": state["target"]}
    pf.require(state["operation"] == "settled" and OPEN.is_file(), "A backend operation is unresolved.")
    check_admission(state)
    current = state["current"]
    return dict(target=current["target"], image=current["image_ref"],
                generation=current["journal_generation"], revision=state["delivery_revision"])


def inspect(volume, action):
    pf.require(action in ("bootstrap", "rollout"), "Unknown deployment action.")
    target = rt.binding(volume)
    if action == "rollout":
        state = read("settled", "stopped")
        if state["operation"] == "stopped":
            check_stopped(state, target)
            current = state["current"]
            return dict(target=current["target"], image=current["image_ref"], paused=True)
    else:
        state = read("prepared")
    info = description(state)
    pf.require(target.items() <= info["target"].items(), "Target changed since the last deployment.")
    return info


def precheck(request, state, target):
    action = request["action"]
    pf.require(action in ("bootstrap", "rollout"), "Unknown deployment action.")
    review = request["review"]
    pf.require(request["expected"] == description(state), "Deployment changed since selection.")
    pf.require(pf.matches(request["revision"], pf.SOURCE_SHA) and
               request["revision"] == review["source_sha"], "Unexpected publication source.")
    receipt, manifest = (base64.b64decode(request[key], validate=True) for key in ("receipt", "manifest"))
    image_id = pf.publication_matches_review(receipt, manifest, review)
    qualified = review["qualification"]
    pf.fields(qualified, "qualification", "image_ref", "image_id", *FORMAT)
    pf.require(qualified["image_ref"] == review["image_ref"] and qualified["image_id"] == image_id,
               "Qualification does not match the candidate.")
    pf.observed_format(qualified, "qualification")
    if action == "bootstrap":
        pf.require(state["operation"] == "prepared" and state["target"] == request["target"] == target
                   and not any((rt.ROOT / "postgres").iterdir()), "Bootstrap requires a prepared, empty store.")
        return qualified
    cid, db, bound = live(state, target)
    current, previous = state["current"], state["previous"]
    fence = dict(observation_id=secrets.token_hex(16), journal_generation=current["journal_generation"])
    observations = {
        "host": take(bound, pf.HOST),
        "container": dict(take(bound, pf.COMPOSE), container_id=cid,
                          image_ref=current["image_ref"], image_id=current["image_id"]),
        "ingress": dict(take(bound, pf.INGRESS), container_id=cid),
        "store": {**take(bound, pf.STORE), **take(db, FORMAT), "container_id": cid},
        "journal": dict(operation=state["operation"], previous_sha256=pf.predecessor_hash(previous),
                        older_image_refs=state["older"]),
    }
    pf.check(receipt, manifest, dict(
        action=action, review=review, current=current, previous=previous, target=request["target"],
        fence=fence, live={k: dict(v, fence=fence) for k, v in observations.items()}))
    return qualified


def hosted_settings():
    path = rt.PRIVATE / "hosted.json"
    pf.require(path.is_file() and not path.is_symlink(), "Missing or unsafe hosted configuration.")
    info = path.stat()
    pf.require((info.st_uid, info.st_gid) == HOSTED_OWNER and info.st_mode & 0o777 == 0o400,
               "Unexpected hosted configuration permissions.")
    settings = pf.parse_json(pf.read_bytes(path))
    pf.require(isinstance(settings, dict), "Invalid hosted configuration.")
    return settings


def hosted_update(token):
    settings = hosted_settings()
    if token is None:
        if "posthog_token" not in settings:
            return None
        del settings["posthog_token"]
    elif settings.get("posthog_token") == token:
        return None
    else:
        settings["posthog_token"] = token
    data = json.dumps(settings, ensure_ascii=False, separators=(",", ":"), allow_nan=False).encode()
    pf.require(len(data) <= pf.MAX_JSON_BYTES, "Hosted configuration exceeds 64 KiB.")
    return data


def install_hosted(data):
    if data is not None:
        rt.write(rt.PRIVATE / "hosted.json", data, 0o400, owner=HOSTED_OWNER)


def disable_analytics(volume):
    check_stopped(read("stopped"), rt.binding(volume))
    install_hosted(hosted_update(None))


def deploy(request, volume):
    bootstrap = request["action"] == "bootstrap"
    state = read("prepared" if bootstrap else "settled")
    target = rt.binding(volume)
    qualified = precheck(request, state, target)
    token = request.get("posthog_token")
    pf.require(token is None or pf.matches(token, pf.POSTHOG_TOKEN),
               "Invalid PostHog configuration for this operation.")
    hosted = hosted_update(token)
    pf.require(shutil.disk_usage(rt.ROOT).free >= 2_000_000_000, "Insufficient backend storage reserve.")
    archive = rt.cache_image(qualified["image_ref"], qualified["image_id"])
    try:
        pf.require(shutil.disk_usage(rt.ROOT).free >= 2_000_000_000, "Insufficient storage after image staging.")
        pf.require(rt.binding(volume) == target, "Target changed while staging the image.")
        before = rt.site()
    except Exception:
        archive.unlink(missing_ok=True)
        raise
    state["candidate"] = qualified["image_ref"]
    save(state, "pending")
    close()
    stack = rt.Stack(qualified)
    install_hosted(hosted)
    if bootstrap:
        stack.start(initialize=True)
    else:
        stack.compose("stop", "gateway", "backend")
    stack.start()
    cid, db = stack.observe()
    ca = pf.sha256(rt.CA.read_bytes())
    bound = {**rt.binding(volume), **take(db, DB_IDS)}
    pf.target(bound)
    pf.require(take(db, FORMAT) == take(qualified, FORMAT) and target.items() <= bound.items()
               and (bootstrap or (bound == request["target"] and db["namespace"] == state["namespace"]
                                   and ca == state["ca_sha256"])) and rt.site() == before,
               "Post-deployment checks failed; leave admission closed.")
    if state["previous"]:
        state["older"].append(state["previous"]["image_ref"])
    state["previous"] = state.get("current")
    state["current"] = dict(target=bound, container_id=cid, journal_generation=secrets.token_hex(16),
                            **take(qualified, ("image_ref", "image_id", "schema", "postgres_version_num")))
    state.update(namespace=db["namespace"], ca_sha256=ca, delivery_revision=request["revision"],
                 previous_publication=state.get("publication"), publication=request["review"])
    state.pop("target", None)
    del state["candidate"]
    if bootstrap:
        configure_backup(db["namespace"])
    os.replace(archive, rt.ROOT / "backend.tar")
    publish(state)


def suspended_token():
    digest = hashlib.sha256()
    for path in (JOURNAL, rt.CA, rt.ROOT / "backend.tar", *sorted(rt.PRIVATE.iterdir())):
        pf.require(path.is_file() and not path.is_symlink(), "Invalid backend handoff input.")
        with path.open("rb") as stream:
            digest.update(path.name.encode() + b"\0" + hashlib.file_digest(stream, "sha256").digest())
    return digest.hexdigest()


def handoff_source(volume, scope, approval):
    if approval is None:
        pf.require(scope == rt.ingress_scope(), "Replacement backend configuration differs.")
    else:
        source, destination = rt.ingress_transition(approval)
        pf.require(scope == destination, "Unexpected replacement ingress.")
    state = check(volume)
    original = state["current"]["target"]
    pf.target(original)
    if state["previous"] is not None:
        pf.deployment(state["previous"], "previous deployment", original)
    if approval is not None:
        pf.require(original["ingress_scope_sha256"] == source and "admin_email" not in hosted_settings(),
                   "Expected the approved source with admin access disabled.")
    return state


def fence(volume, scope, verified=None, approval=None):
    state = handoff_source(volume, scope, approval)
    with SUCCESS.with_name("transfer.lock").open("a") as lock:
        try:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            raise pf.Refusal("A backup is in progress.") from None
        pf.require(rt.run("systemctl", "show", "-p", "ActiveState", "--value", "situate-backup.service")
                   == "inactive", "Inspect the running or failed backup before moving storage.")
        if verified is None:
            rt.run("/usr/local/lib/situate/state.sh", "freeze")
            return
        evidence = rt.run("/usr/local/lib/situate/state.sh", "evidence")
        pf.require(pf.sha256(evidence.encode()) == verified, "Frozen publication changed after verification.")
        if approval is not None:
            state["ingress_transition"] = approval
        suspend(state)


def suspend(state):
    state["stay_stopped"] = state["operation"] == "stopped"
    save(state, "suspending")
    close()
    rt.run("systemctl", "disable", "--now", MONITOR, TIMER)
    stack = rt.Stack(state["current"])
    if not state["stay_stopped"]:
        stack.compose("stop", "gateway", "backend")
    pg = rt.container("postgres")
    state["heads"] = heads(pg)
    stack.compose("down", "--timeout", "60")
    save(state, "suspended")
    token = suspended_token()
    rt.run("umount", rt.ROOT)
    print(token)


def heads(pg):
    return pf.sha256(rt.sql(pg["Id"], """
        SELECT DISTINCT ON (copy_id) copy_id, counter, encode(entry_hash,'hex')
        FROM sync.workspace_log ORDER BY copy_id, counter DESC
    """).encode())


def resume(volume, token, approval=None):
    pf.require(pf.matches(token, rt.HEX) and not VOLUME.exists(), "Invalid suspension or occupied target.")
    rt.mount(volume)
    pf.require(suspended_token() == token, "Handoff receipt differs from attached backend storage.")
    state = read("suspended")
    reopen(state, volume, handoff=True, approval=approval)


def reopen_target(state, volume, handoff, approval):
    target = rt.binding(volume)
    original = state["current"]["target"]
    pf.target(original)
    expected = dict(original)
    if handoff:
        expected.update(take(target, ("server_id", "host_key_sha256")))
    if "ingress_transition" in state or approval is not None:
        pf.require(handoff and approval is not None and state.get("ingress_transition") == approval,
                   "Missing or inconsistent suspended ingress approval.")
        source, destination = rt.ingress_transition(approval, candidate=True)
        pf.require(original["ingress_scope_sha256"] == source and "admin_email" not in hosted_settings(),
                   "Unexpected suspended ingress or active admin access.")
        expected["ingress_scope_sha256"] = destination
    if state["previous"] is not None:
        pf.deployment(state["previous"], "previous deployment", original)
    bound = {**target, **take(original, DB_IDS)}
    pf.target(bound)
    pf.require(bound == expected, "Backend target changed.")
    return target


def reopen(state, volume, handoff=False, activate=False, approval=None):
    target = reopen_target(state, volume, handoff, approval)
    stopped = state.pop("stay_stopped") if handoff else state["operation"] == "stopped" and not activate
    pf.require(type(stopped) is bool, "Invalid backend activation state.")
    current = state["current"]
    save(state, "resuming")
    close()
    if handoff:
        install_access(volume)
        rt.run("docker", "image", "load", "-i", rt.ROOT / "backend.tar", timeout=300)
    stack = rt.Stack(current)
    if stopped:
        stack.start_database()
        db = rt.stopped_store()
    else:
        stack.start()
        cid, db = stack.observe()
        current["container_id"] = cid
    pf.require(take(db, DB_IDS) == take(current["target"], DB_IDS)
               and db["namespace"] == state["namespace"] and pf.sha256(rt.CA.read_bytes()) == state["ca_sha256"]
               and pf.observed_format(db, "resumed store") == pf.deployment(current, "current", current["target"])
               and (not handoff or state["heads"] == heads(rt.container("postgres"))),
               "Backend handoff changed the store or trust anchor.")
    if approval is not None:
        pf.require(rt.binding(volume) == target, "Backend target changed during ingress transition.")
    for record in (current, state["previous"]):
        if record:
            record["target"].update(target)
    current["journal_generation"] = secrets.token_hex(16)
    state.pop("heads", None)
    state.pop("ingress_transition", None)
    configure_backup(state["namespace"])
    if stopped:
        save(state, "stopped")
    else:
        publish(state)
