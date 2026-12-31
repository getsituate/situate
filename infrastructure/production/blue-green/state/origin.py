"""Install or gracefully reload the state host's read-only publication origin."""

import argparse
import fcntl
import os
import re
from pathlib import Path
import subprocess
import sys
import time
import uuid


HERE = Path(__file__).resolve().parent
ORIGIN = HERE / 'origin'
ACTIVE = ORIGIN / 'active.conf'
PENDING = ORIGIN / 'pending'
CONFIG_OWNER = (0, 101)  # Host root and the read-only Nginx container's group.
COMPOSE = ('docker', 'compose', '--env-file', '/dev/null', '-f', str(HERE / 'compose.yaml'))


def run(*args):
    return subprocess.check_output(args, text=True, timeout=30).strip()


def render(source, qualification, generation):
    rules = sys.stdin.read() if source == Path('-') else source.read_text()
    replacements = {
        'http {': 'http {\n' + qualification.read_text(),
        '        root /usr/share/nginx/html;': '        root /srv/website/current;',
        '        location = /healthz {': (
            '        location = /healthz {\n'
            f'            add_header X-Origin-Generation {generation} always;'),
    }
    for line in replacements:
        if rules.splitlines().count(line) != 1:
            raise ValueError(f'Expected exactly one Nginx directive: {line}')
    return '\n'.join(replacements.get(line, line) for line in rules.splitlines()) + '\n'


def serving_container():
    cid = run(*COMPOSE, 'ps', '-q', 'website')
    image = run(*COMPOSE, 'config', '--images', 'website')
    if not cid or not image.startswith('nginx@sha256:') or run(
            'docker', 'inspect', '-f', '{{.Config.Image}}', cid) != image:
        raise RuntimeError('Expected one running origin with the installed Nginx digest.')
    return cid


def active_config():
    match = re.fullmatch(r'include /origin/([0-9a-f]{32}\.conf);\n', ACTIVE.read_text())
    if not match:
        raise RuntimeError('Unexpected active Nginx configuration.')
    return (ORIGIN / match[1]).resolve(strict=True)


def write_config(path, content):
    fd = os.open(path, os.O_CREAT | os.O_EXCL | os.O_WRONLY, 0o600)
    with os.fdopen(fd, 'w') as output:
        output.write(content)
        output.flush()
        os.fchown(fd, *CONFIG_OWNER)
        os.fchmod(fd, 0o640)


def activate(candidate):
    temporary = ORIGIN / (uuid.uuid4().hex + '.tmp')
    write_config(temporary, f'include /origin/{candidate.name};\n')
    os.replace(temporary, ACTIVE)


def reload_and_check(cid, candidate):
    # The bind mount must see the atomic replacement before the master opens it.
    run('docker', 'exec', cid, 'sh', '-ec', '''
        for attempt in 1 2 3 4 5; do
            if grep -Fxq "include /origin/$1;" /origin/active.conf; then exit 0; fi
            sleep 0.2
        done
        exit 1
    ''', 'sh', candidate.name)
    # A successful HUP delivery does not mean the master accepted the new rules.
    run('docker', 'kill', '--signal=HUP', cid)
    deadline = time.monotonic() + 15
    while time.monotonic() < deadline:
        try:
            headers = run('docker', 'exec', cid, 'sh', '-ec',
                          'wget -T 2 -t 1 -S -O /dev/null http://127.0.0.1:8080/healthz 2>&1')
            if f'X-Origin-Generation: {candidate.stem}' in headers:
                run('docker', 'exec', cid, 'sh', '-ec', '''
                    set -o pipefail
                    fetch() { wget -T 2 -t 1 -qO- "http://127.0.0.1:8080/$1"; }
                    fetch '' >/dev/null
                    for file in update.json download.json; do
                        fetch "releases/current/$file" | cmp - "/srv/distribution/current-release/$file"
                        if test -L /srv/distribution/current-windows-release; then
                            fetch "releases/windows/current/$file" | cmp - "/srv/distribution/current-windows-release/windows-$file"
                        fi
                    done
                ''')
                private = run('docker', 'exec', cid, 'sh', '-ec',
                              'wget -T 2 -t 1 -S -O /dev/null http://127.0.0.1:8081/healthz 2>&1')
                if 'HTTP/1.1 204 ' in private:
                    return
        except subprocess.CalledProcessError:
            pass
        time.sleep(0.25)
    raise RuntimeError('Origin did not serve the expected generation, website and qualification route.')


def install(action, source, qualification):
    with (ORIGIN / 'lock').open('a') as lock:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        if PENDING.exists():
            raise RuntimeError('Inspect the pending reload before changing the origin.')
        if action == 'prepare' and os.path.lexists(ACTIVE):
            raise RuntimeError('Origin already configured; use reload.')
        candidate = ORIGIN / (uuid.uuid4().hex + '.conf')
        rules = render(source, qualification, candidate.stem)
        write_config(candidate, rules)
        test = ('nginx', '-t', '-c', '/origin/' + candidate.name)
        if action == 'prepare':
            run(*COMPOSE, 'run', '--rm', '--no-deps', '-T', '--entrypoint', test[0], 'website', *test[1:])
            activate(candidate)
            return

        previous = active_config()
        cid = serving_container()
        run('docker', 'exec', cid, *test)
        PENDING.write_text(f'{previous.name}\n{candidate.name}\n')
        activate(candidate)
        try:
            reload_and_check(cid, candidate)
        except BaseException:
            activate(previous)
            reload_and_check(cid, previous)
            PENDING.unlink()
            raise
        PENDING.unlink()


def reload_origin(source):
    run('/usr/local/lib/situate/state.sh', 'writable')
    run('/usr/bin/systemctl', 'is-active', '--quiet', 'situate-serving.service')
    install('reload', source, Path('/usr/local/lib/situate/qualification-nginx.conf'))


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('action', choices=['prepare', 'reload'])
    parser.add_argument('source', type=Path)
    args = parser.parse_args()
    with open('/run/situate-state/lock', 'a') as lease:
        fcntl.flock(lease, fcntl.LOCK_EX | fcntl.LOCK_NB)
        if args.action == 'reload':
            reload_origin(args.source)
        else:
            run('/usr/local/lib/situate/state.sh', 'check')
            install(args.action, args.source, Path('/usr/local/lib/situate/qualification-nginx.conf'))
