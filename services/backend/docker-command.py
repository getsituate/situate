import os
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


def compose_args(args):
    prefix = ["--env-file", "/dev/null", "--project-directory", STACK,
              "--file", os.path.join(STACK, "compose.yaml"), "--project-name"]
    if (args[:7] != prefix or len(args) < 9
            or not re.fullmatch(r"[a-z0-9][a-z0-9_-]{0,62}", args[7])):
        sys.exit(UNSUPPORTED)
    prefix.append(args[7])
    command = args[8:]
    smtp = ["--file", os.path.join(STACK, "compose.smtp.yaml")]
    if command[:2] == smtp:
        prefix.extend(smtp)
        command = command[2:]

    probe = ["exec", "-T", "postgres", *PSQL]
    start = ["up", "--detach", "--no-build"]
    restart = [*start, "--no-deps", "--force-recreate", "--timeout", "1"]
    for allowed in [
        [*start, "--wait", "--wait-timeout", "60", "postgres", "mailpit"],
        [*start, "--pull", "never", "--wait", "--wait-timeout", "60", "postgres", "mailpit"],
        [*start, "--no-deps", "backend"],
        [*restart, "backend"],
        [*restart, "--wait", "--wait-timeout", "60", "postgres"],
        ["stop", "--timeout", "1", "backend"],
        ["ps", "--status", "running", "--services"],
        ["port", "backend", "8080"], ["port", "mailpit", "8025"],
        [*probe, "-Atqc", "SELECT to_regclass('public.store_format') IS NOT NULL"],
        [*probe, *ON_ERROR, "-c", r"\password situate"],
    ]:
        if command == allowed:
            return [*prefix, *allowed]
    for service in ("backend", "postgres", "mailpit"):
        logs = ["logs", "--no-color", "--tail", "20", service]
        if command == logs:
            return [*prefix, *logs]
    verify = [*probe, "-Atq", *ON_ERROR, "-v"]
    if (command[:-3] == verify and command[-2] == "-v"
            and re.fullmatch(r"expected_namespace=[a-f0-9]{64}", command[-3])
            and re.fullmatch(r"(?:checkpoint=[a-z-]+|journey=--sync-workspace[a-z-]*)", command[-1])):
        return [*prefix, *verify, command[-3], "-v", command[-1]]
    sys.exit(UNSUPPORTED)


def smoke_args(args):
    proxies = [name for kind in ("HTTP", "HTTPS", "FTP", "NO", "ALL")
               for name in (kind + "_PROXY", kind.lower() + "_proxy")]
    flags = [value for name in proxies for value in ("--env", name + "=")]
    if len(args) != 5:
        sys.exit(UNSUPPORTED)
    postgres, project, run, work, builder = args
    if (not re.fullmatch(r"[a-f0-9]{12,64}", postgres)
            or not re.fullmatch(r"[a-z0-9][a-z0-9_-]{0,62}", project)
            or not re.fullmatch(r"[a-f0-9]{32}", run)
            or not re.fullmatch(r"/[^\x00-\x1f:]+/situate-sync\.[a-zA-Z0-9]+", work)
            or not re.fullmatch(r"rust:[a-z0-9.-]+@sha256:[a-f0-9]{64}", builder)):
        sys.exit(UNSUPPORTED)
    return ["run", "--rm", "--network", "container:" + postgres,
            "--label", "com.docker.compose.project=" + project,
            "--label", "org.getsituate.sync.run=" + run,
            "--volume", STACK + ":/src:ro", "--workdir", "/src", *flags,
            "--env", "SITUATE_SYNC_TEST_DATABASE_URL", "--volume", work + "/records:/records",
            "--env", "CARGO_TARGET_DIR=/tmp/sync-target", builder, "sh", "-ec",
            "cargo test --locked --features postgres-tests && cargo run --locked --example smoke_records -- /records"]


OPTIONS = {
    "build": "--provenance=false --sbom=false --build-arg --tag",
    "image": "--input --output --quiet --filter",
    "logs": "--follow",
    "network": "-q --filter",
    "ps": "-aq --all --filter --format --quiet --no-trunc",
    "rm": "-f",
    "stop": "--time",
    "volume": "--filter --format",
}


def docker_args(args):
    verb = args[0]
    if verb == "compose":
        return ["compose", *compose_args(args[1:])]
    if verb == "postgres-tests":
        return smoke_args(args[1:])
    if verb == "exec":
        query = [*PSQL, "-Atq", *ON_ERROR, "-c",
                 "SELECT pg_catalog.encode(namespace, 'hex') FROM public.service_state WHERE id = 1"]
        if args[2:] == query and re.fullmatch(r"[a-f0-9]{64}", args[1]):
            return ["exec", args[1], *query]
        sys.exit(UNSUPPORTED)
    subcommands = {"image": ["save", "load", "ls", "rm"], "network": ["ls", "rm"], "volume": ["ls", "rm"]}
    if verb not in OPTIONS or (verb in subcommands and (len(args) < 2 or args[1] not in subcommands[verb])):
        sys.exit(UNSUPPORTED)
    options = OPTIONS[verb].split()
    result = [verb]
    for arg in args[1:]:
        if arg in options or re.fullmatch(r"[a-zA-Z0-9_/{][^\x00-\x1f\x7f]*", arg):
            result.append(arg)
        else:
            sys.exit(UNSUPPORTED)
    return result


def stack_command(argv):
    if (len(argv) >= 4 and argv[:2] == ["docker", "--host"]
            and re.fullmatch(r"unix:///[^\x00-\x1f\x7f]+", argv[2])):
        return ["docker", "--host", argv[2], *docker_args(argv[3:])]
    if (len(argv) == 4 and argv[:2] == ["node", "client/scripts/test-native.mjs"]
            and re.fullmatch(r"--sync-workspace(?:-[a-z]+)*", argv[2])
            and os.path.isabs(argv[3]) and os.path.basename(argv[3]) == "native-vm-handoff.json"):
        return ["node", os.path.join(ROOT, "client/scripts/test-native.mjs"), argv[2], argv[3]]
    native_test = [
        "node", os.path.join(ROOT, "tools/run-coordinated.mjs"), "--", "cargo", "test",
        "--locked", "-p", "situate-client", "--lib",
        "sync_account::client::tests::workspace_smoke::two_native_sessions_publish_and_restore_a_workspace",
        "--", "--ignored", "--exact",
    ]
    if argv == native_test:
        return native_test
    sys.exit("Unsupported stack command")


def run(deadline, argv):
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
    child = subprocess.Popen(stack_command(argv), start_new_session=True)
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


if __name__ == "__main__":
    sys.exit(run(float(sys.argv[1]), sys.argv[2:]))
