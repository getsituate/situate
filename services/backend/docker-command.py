import os
from pathlib import Path
import re
import signal
import subprocess
import sys
import time


ROOT = os.path.realpath(os.path.join(os.path.dirname(__file__), "../.."))


STACK = os.path.join(ROOT, "services/backend")
PSQL = ["psql", "-X", "-U", "situate", "-d", "situate"]
ON_ERROR = ["-v", "ON_ERROR_STOP=1"]
UNSUPPORTED = "Unsupported stack command"


def setting(name, pattern):
    value = os.environ.get(name, "")
    if not re.fullmatch(pattern, value):
        sys.exit(UNSUPPORTED)
    return value


def compose_actions():
    probe = ["exec", "-T", "postgres", *PSQL]
    start = ["up", "--detach", "--no-build"]
    restart = [*start, "--no-deps", "--force-recreate", "--timeout", "1"]
    dependencies = ["--wait", "--wait-timeout", "60", "postgres", "mailpit"]
    actions = {
        "dependencies": [*start, *dependencies],
        "vm-dependencies": [*start, "--pull", "never", *dependencies],
        "start-backend": [*start, "--no-deps", "backend"],
        "restart-backend": [*restart, "backend"],
        "restart-postgres": [*restart, "--wait", "--wait-timeout", "60", "postgres"],
        "stop-backend": ["stop", "--timeout", "1", "backend"],
        "services": ["ps", "--status", "running", "--services"],
        "backend-port": ["port", "backend", "8080"],
        "mailpit-port": ["port", "mailpit", "8025"],
        "initialized": [*probe, "-Atqc", "SELECT to_regclass('public.store_format') IS NOT NULL"],
        "rotate-password": [*probe, *ON_ERROR, "-c", r"\password situate"],
    }
    for service in ("backend", "postgres", "mailpit"):
        actions["logs-" + service] = ["logs", "--no-color", "--tail", "20", service]
    return actions


def journey():
    return setting("STACK_JOURNEY", r"--sync-workspace(?:-[a-z]+)*")


def proxy_flags(flag):
    names = [name for kind in ("HTTP", "HTTPS", "FTP", "NO", "ALL")
             for name in (kind + "_PROXY", kind.lower() + "_proxy")]
    return [value for name in names for value in (flag, name + "=")]


def docker_action(action, project, run, work):
    compose = compose_actions()
    if action in ("verify-store", "verify-access"):
        namespace = setting("STACK_NAMESPACE", r"[a-f0-9]{64}")
        variable = ("journey=" + journey() if action == "verify-store"
                    else "checkpoint=" + setting("STACK_CHECKPOINT", r"[a-z-]+"))
        compose[action] = ["exec", "-T", "postgres", *PSQL, "-Atq", *ON_ERROR,
                           "-v", "expected_namespace=" + namespace, "-v", variable]
    if action in compose:
        prefix = ["compose", "--env-file", "/dev/null", "--project-directory", STACK,
                  "--file", os.path.join(STACK, "compose.yaml"), "--project-name", project]
        if os.environ.get("SYNC_STACK_SMTP_FILE"):
            prefix.extend(["--file", os.path.join(STACK, "compose.smtp.yaml")])
        return [*prefix, *compose[action]]

    tag = "situate-backend-stack:" + run
    image = os.path.join(work, "image.tar")
    labels = ["--filter", "label=com.docker.compose.project=" + project,
              "--filter", "label=org.getsituate.sync.run=" + run]
    containers = ["ps", "--quiet", "--no-trunc", *labels, "--filter"]
    actions = {
        "build": ["build", "--provenance=false", "--sbom=false", *proxy_flags("--build-arg"),
                  "--build-context", "admin=" + os.path.join(work, "admin"), "--tag", tag, STACK],
        "save-image": ["image", "save", "--output", image, tag],
        "load-image": ["image", "load", "--input", image],
        "list-image": ["image", "ls", "--quiet", "--filter", "reference=" + tag],
        "remove-image": ["image", "rm", tag],
        "containers": ["ps", "-aq", *labels],
        "networks": ["network", "ls", "-q", *labels],
        "volume-owner": ["volume", "ls", "--filter", "name=^" + project + "_pgdata$", "--format",
                         '{{.Label "com.docker.compose.project"}}/{{.Label "org.getsituate.sync.volume-owner"}}'],
        "remove-volume": ["volume", "rm", project + "_pgdata"],
        "backend-id": [*containers, "label=com.docker.compose.service=backend"],
        "postgres-id": [*containers, "label=com.docker.compose.service=postgres", "--filter", "volume=" + project + "_pgdata"],
        "states": ["ps", "--all", *labels, "--format", '{{.Label "com.docker.compose.service"}} {{.State}}'],
    }
    if action in actions:
        return actions[action]
    if action in ("stop-containers", "remove-containers"):
        ids = setting("STACK_IDS", r"[a-z0-9-]+(?:\n[a-z0-9-]+)*").splitlines()
        if any(not identifier[0].isalnum() for identifier in ids):
            sys.exit(UNSUPPORTED)
        return ["stop", "--time", "1", *ids] if action == "stop-containers" else ["rm", "-f", *ids]
    if action == "remove-network":
        return ["network", "rm", setting("STACK_NETWORK", r"[a-z0-9][a-z0-9-]*")]
    if action == "follow":
        return ["logs", "--follow", setting("STACK_CONTAINER", r"[a-f0-9]{64}")]
    if action == "namespace":
        return ["exec", setting("STACK_CONTAINER", r"[a-f0-9]{64}"), *PSQL, "-Atq", *ON_ERROR, "-c",
                "SELECT pg_catalog.encode(namespace, 'hex') FROM public.service_state WHERE id = 1"]
    if action == "postgres-tests":
        postgres = setting("STACK_CONTAINER", r"[a-f0-9]{12,64}")
        builder = setting("STACK_BUILDER", r"rust:[a-z0-9.-]+@sha256:[a-f0-9]{64}")
        return ["run", "--rm", "--network", "container:" + postgres,
                "--label", "com.docker.compose.project=" + project,
                "--label", "org.getsituate.sync.run=" + run,
                "--volume", STACK + ":/src:ro", "--workdir", "/src", *proxy_flags("--env"),
                "--env", "SITUATE_SYNC_TEST_DATABASE_URL", "--volume", work + "/records:/records",
                "--env", "CARGO_TARGET_DIR=/tmp/sync-target", builder, "sh", "-ec",
                "cargo test --locked --features postgres-tests && cargo run --locked --example smoke_records -- /records"]
    sys.exit(UNSUPPORTED)


def stack_command():
    if len(sys.argv) != 3:
        sys.exit(UNSUPPORTED)
    action = sys.argv[2]
    work = setting("STACK_WORK", r"/[^\x00-\x1f:]+/situate-sync\.[a-zA-Z0-9]+")
    if os.path.realpath(work) != work:
        sys.exit(UNSUPPORTED)
    if action == "admin":
        output = os.path.join(work, "admin")
        os.mkdir(output)
        build = ["npm", "--prefix", os.path.join(ROOT, "client"), "run", "build",
                 "--workspace", "@situate/admin", "--", "--outDir", output]
        if os.environ.get("SITUATE_COORDINATED_WORKTREE") == ROOT:
            return build
        return ["node", os.path.join(ROOT, "tools/run-coordinated.mjs"), "--", *build]
    if action == "native-test":
        return [
            "node", os.path.join(ROOT, "tools/run-coordinated.mjs"), "--", "cargo", "test",
            "--locked", "-p", "situate-client", "--lib",
            "sync_account::client::tests::workspace_smoke::two_native_sessions_publish_and_restore_a_workspace",
            "--", "--ignored", "--exact",
        ]
    if action == "native-vm":
        return ["node", os.path.join(ROOT, "client/scripts/test-native.mjs"), journey(),
                os.path.join(work, "native-vm-handoff.json")]
    endpoint = setting("STACK_ENDPOINT", r"unix:///[^\x00-\x1f\x7f]+")
    project = setting("STACK_PROJECT", r"[a-z0-9][a-z0-9_-]{0,62}")
    run_id = setting("SYNC_STACK_RUN", r"[a-f0-9]{32}")
    return ["docker", "--host", endpoint, *docker_action(action, project, run_id, work)]


def run(deadline):
    if deadline and time.monotonic() >= deadline:
        sys.exit("Docker command timed out")

    child = None
    interrupted = 0
    stop_by = 0.0

    def send(signum):
        try:
            os.killpg(child.pid, signum)
            return True
        except ProcessLookupError:
            return False

    def stop(signum, _frame):
        nonlocal interrupted, stop_by
        if not interrupted:
            interrupted = signum
            stop_by = time.monotonic() + 0.25
            if child is not None:
                send(signum)

    for signum in (signal.SIGINT, signal.SIGTERM, signal.SIGHUP):
        signal.signal(signum, stop)
    child = subprocess.Popen(stack_command(), start_new_session=True)
    if interrupted:
        send(interrupted)

    while True:
        now = time.monotonic()
        if deadline and now >= deadline:
            send(signal.SIGKILL)
            child.wait()
            sys.exit("Docker command timed out")
        if interrupted and now >= stop_by:
            send(signal.SIGKILL)
            child.wait()
            return 125
        try:
            status = child.wait(timeout=min(0.1, deadline - now) if deadline else 0.1)
        except subprocess.TimeoutExpired:
            continue
        if interrupted and send(signal.SIGKILL):
            return 125
        return status if status >= 0 else 128 - status


def check_admin_output(root):
    assets = root / "assets"
    index = root / "index.html"
    if (set(root.iterdir()) != {index, assets} or index.is_symlink() or not index.is_file()
            or assets.is_symlink() or not assets.is_dir()):
        sys.exit("Invalid admin build output")
    files = list(assets.iterdir())
    if assets / "licenses.txt" not in files or not any(path.suffix == ".js" for path in files):
        sys.exit("Incomplete admin build output")
    for path in files:
        if (path.is_symlink() or not path.is_file() or
                not re.fullmatch(r"licenses\.txt|[a-zA-Z0-9_-]+\.(?:js|css|svg|png|webp|ico|woff2)", path.name)):
            sys.exit("Unexpected admin asset")
    for path in [index, *files]:
        path.chmod(0o644)


if __name__ == "__main__":
    status = run(float(sys.argv[1]))
    if status == 0 and sys.argv[2] == "admin":
        check_admin_output(Path(os.environ["STACK_WORK"]) / "admin")
    sys.exit(status)
