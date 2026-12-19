import os
import re
import signal
import subprocess
import sys
import time


ROOT = os.path.realpath(os.path.join(os.path.dirname(__file__), "../.."))


def stack_command(argv):
    if (len(argv) >= 4 and argv[:2] == ["docker", "--host"]
            and re.fullmatch(r"unix:///[^\x00-\x1f\x7f]+", argv[2])
            and argv[3] in {"build", "compose", "exec", "image", "logs", "network",
                            "ps", "rm", "run", "stop", "volume"}):
        return ["docker", "--host", *argv[2:]]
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
