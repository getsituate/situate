"""Hold the existing site and release locks for the lifetime of a promotion SSH channel."""

from contextlib import contextmanager
import fcntl
import json
import os
from pathlib import Path
import runpy
import stat
import sys
import tempfile


@contextmanager
def publication_locks(site='/run/situate-state/lock', release='/opt/situate/release.lock', uid=1100):
    with open(site, 'a') as lock:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        fd = os.open(release, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
        try:
            info = os.fstat(fd)
            if not stat.S_ISREG(info.st_mode) or info.st_uid != uid or info.st_nlink != 1:
                raise ValueError('Unexpected release lock.')
            fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
            if not os.path.samestat(info, os.stat(release, follow_symlinks=False)):
                raise ValueError('Release lock changed.')
            yield
        finally:
            os.close(fd)


def serve(origin, locks=publication_locks):
    with locks():
        print('ok', flush=True)
        for line in sys.stdin:
            if line != 'ping\n':
                rules = json.loads(line)
                if not isinstance(rules, str):
                    raise ValueError('Expected Nginx rules.')
                helper = runpy.run_path(origin)
                with tempfile.NamedTemporaryFile('w') as source:
                    source.write(rules)
                    source.flush()
                    helper['reload_origin'](Path(source.name))
            print('ok', flush=True)


if __name__ == '__main__':
    serve(sys.argv[1])
