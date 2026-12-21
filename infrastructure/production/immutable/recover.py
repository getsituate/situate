#!/usr/bin/python3 -I
"""Restart only the serving instance, never a builder or either side of a transfer."""
import fcntl
import json
import os
from pathlib import Path
import re
import sys
import time

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
from host import rollout, runtime as rt
from preflight import Refusal, require

STATE = HERE / 'state.sh'
BACKEND = HERE / 'backend-host.py'
SERVICE = 'situate-serving.service'
RUN = Path('/run/situate-state')
BINDING = Path('/etc/situate/serving-boot.json')


def verify(ids):
    require(isinstance(ids, list) and len(ids) in (2, 3) and
            all(isinstance(v, str) and re.fullmatch('[1-9][0-9]{0,14}', v) for v in ids)
            and len(set(ids[1:])) == len(ids[1:]), 'Invalid boot identity.')
    instance = rt.run('/usr/bin/python3', '-I', HERE / 'host-enrollment.py', '--instance-id', timeout=10)
    require(instance == ids[0], 'Boot permission belongs to another instance.')
    configured = [rollout.VOLUME.read_text()] if os.path.lexists(rollout.VOLUME) else []
    require(ids[2:] == configured, 'Backend volume configuration changed.')
    for volume in ids[1:]:
        rt.volume_device(volume)


def arm(ids):
    with (RUN / 'lock').open('a') as lock:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        verify(ids)
        require(not os.path.lexists(BINDING) and (RUN / 'volume').read_text().strip() == ids[1],
                'Unexpected publication lease or existing boot permission.')
        rt.run(STATE, 'writable')
        rt.run('systemctl', 'is-active', SERVICE)
        if len(ids) == 3:
            rt.run(BACKEND, 'check', ids[2])
        BINDING.parent.mkdir(mode=0o700, exist_ok=True)
        rt.write(BINDING, json.dumps(ids).encode())


def check_https():
    # Compose readiness can precede Caddy loading the persisted certificate.
    for attempt in range(10):
        try:
            rt.site()
            return
        except Refusal:
            if attempt == 9:
                raise
            time.sleep(2)


def recover():
    require(BINDING.is_file() and not BINDING.is_symlink() and BINDING.stat().st_uid == os.geteuid()
            and BINDING.stat().st_mode & 0o777 == 0o600, 'Invalid boot permission.')
    ids = json.loads(BINDING.read_bytes())
    verify(ids)
    require(not RUN.exists() and not rt.GATE.exists(), 'Recovery requires a fresh boot.')
    # An interruption after the first mount must not replay on the next boot.
    BINDING.unlink()
    rt.run('sync', '-f', BINDING.parent)
    rt.run(STATE, 'mount', ids[1])
    # Website and release publications can advance after the last host transfer.
    digests = rt.run('/usr/bin/python3', HERE / 'verify-state.py').split()
    require(len(digests) == 3, 'Expected a settled website and both feeds.')
    rt.run(STATE, 'bind', *digests)
    rt.run('systemctl', 'start', SERVICE, timeout=180)
    try:
        check_https()
        if len(ids) == 3:
            rt.run(BACKEND, 'boot', ids[2], timeout=480)
            rt.run(BACKEND, 'check', ids[2])
        rt.run(STATE, 'enable', '--confirm-publication')
    except Exception:
        if len(ids) == 3:
            rollout.close()
        rt.run('systemctl', 'stop', SERVICE)
        raise
    arm(ids)


if __name__ == '__main__':
    os.umask(0o077)
    try:
        require(os.geteuid() == 0, 'Root access required.')
        if sys.argv[1:] == ['boot']:
            recover()
        elif sys.argv[1:2] == ['arm']:
            arm(sys.argv[2:])
        else:
            sys.exit('Expected boot or arm SERVER PUBLICATION [BACKEND].')
    except Refusal as error:
        sys.exit(str(error))
    except (OSError, ValueError):
        sys.exit('Inspect boot permission, both mounts and publication journals before recovery.')
