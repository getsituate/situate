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
        elif len(args) in (1, 2) and args[0] == "scope":
            if len(args) == 2:
                rt.ingress_transition(args[1], candidate=True)
            print(rt.ingress_scope())
        elif len(args) == 4 and args[0] == "verify-ingress" and args[1] == rollout.VOLUME.read_text():
            rollout.handoff_source(*args[1:])
        elif len(args) in (3, 4) and args[0] == "fence" and args[1] == rollout.VOLUME.read_text():
            rollout.fence(args[1], args[2], approval=args[3] if len(args) == 4 else None)
        elif len(args) in (4, 5) and args[0] == "suspend" and args[1] == rollout.VOLUME.read_text():
            rollout.fence(*args[1:])
        elif len(args) == 2 and args[0] == "prepare":
            rollout.prepare(args[1])
        elif len(args) in (3, 4) and args[0] == "resume":
            rollout.resume(*args[1:])
        elif len(args) == 2 and args[1] == rollout.VOLUME.read_text():
            action, volume = args
            if action == "check":
                rollout.check(volume)
            elif action == "open-public":
                rollout.open_public(volume)
            elif action == "stop":
                rt.mounted(volume)
                state = rollout.read("settled")
                rollout.save(state, "stopping")
                rollout.close()
                rt.Stack(state["current"]).compose("stop", "gateway", "backend")
                rollout.check_stopped(state, rt.binding(volume))
                rollout.save(state, "stopped")
            elif action == "disable-analytics":
                rt.mounted(volume)
                rollout.disable_analytics(volume)
            elif action == "boot":
                rt.mount(volume)
                rt.GATE.mkdir(mode=0o700, exist_ok=True)
                rollout.reopen(rollout.read("settled", "stopped"), volume)
            elif action == "start":
                rt.mounted(volume)
                rollout.reopen(rollout.read("stopped"), volume, activate=True)
            elif action == "target":
                print(json.dumps(rollout.check(volume)["current"]["target"]))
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
