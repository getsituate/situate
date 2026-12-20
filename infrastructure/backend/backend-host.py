#!/usr/bin/python3 -I
"""Restricted receiver for backend delivery and local host handoff commands."""

import fcntl
import json
import os
from pathlib import Path
import sys

sys.path.insert(0, str(Path(__file__).resolve().parent))
import preflight as pf
from host import rollout, runtime as rt


LOCK = Path("/run/situate-backend.lock")


def main(args):
    pf.require(os.geteuid() == 0, "Root access required.")
    os.umask(0o077)
    with LOCK.open("a") as lock:
        try:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            if args == ["monitor"]:
                return
            raise pf.Refusal("Another backend operation holds the deployment lock.") from None
        if args == ["monitor"]:
            rollout.monitor()
        elif args == ["deploy"]:
            request = pf.parse_json(sys.stdin.buffer.read(pf.MAX_JSON_BYTES + 1))
            volume = rollout.VOLUME.read_text()
            if "inspect" in request:
                pf.fields(request, "inspection", "inspect")
                print(json.dumps(rollout.inspect(volume, request["inspect"])))
            else:
                rollout.deploy(request, volume)
        elif len(args) == 2 and args[0] == "prepare":
            rollout.prepare(args[1])
        elif len(args) == 3 and args[0] == "resume":
            rollout.resume(args[1], args[2])
        elif len(args) == 2 and args[1] == rollout.VOLUME.read_text():
            action, volume = args
            if action == "suspend":
                rollout.suspend(volume)
            elif action == "check":
                rollout.live(rollout.read("settled"), rt.binding(volume))
                pf.require(rollout.OPEN.is_file(), "Backend admission is closed.")
                for timer in (rollout.TIMER, rollout.MONITOR):
                    rt.run("systemctl", "is-active", timer)
            elif action == "stop":
                rt.mounted(volume)
                rollout.close()
                state = rollout.read("settled")
                rollout.save(state, "stopped")
                rt.run("systemctl", "disable", "--now", rollout.MONITOR)
                rt.Stack(state["current"]["image_id"]).compose("stop", "gateway", "backend")
            elif action == "boot":
                rt.mount(volume)
                rt.GATE.mkdir(mode=0o700, exist_ok=True)
                rollout.reopen(rollout.read("settled"), volume)
            elif action == "start":
                rt.mounted(volume)
                rollout.reopen(rollout.read("stopped"), volume)
            elif action == "target":
                rt.mounted(volume)
                print(json.dumps(rollout.read("settled")["current"]["target"]))
            else:
                raise pf.Refusal("Unknown operation.")
        else:
            raise pf.Refusal("Expected the configured backend volume.")


if __name__ == "__main__":
    try:
        main(sys.argv[1:])
    except pf.Refusal as error:
        sys.exit(str(error))
    except Exception:
        sys.exit("Backend operation failed. Inspect the deployment lock, mount and journal.")
