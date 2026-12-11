import os
import signal
import subprocess
import sys
import time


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
    child = subprocess.Popen(argv, start_new_session=True)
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
