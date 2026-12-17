"""Open DbGate on the running development backend's private Docker network."""

import json
import re
import secrets
import signal
import subprocess
import sys
import time
from http.client import HTTPConnection, HTTPException
from pathlib import Path

IMAGE = 'dbgate/dbgate:7.3.7@sha256:098af65d331385ccb4df54b328284a12f0b8083c2594e3dd041a6b27b699875f'
PROJECT = 'com.docker.compose.project'
RUN = 'org.getsituate.sync.run'


def stack_network(docker, postgres):
    # Use immutable IDs: another backend run can reuse both the project and network names.
    raw = subprocess.check_output([
        *docker, 'container', 'inspect', '--format',
        '{{json .Config.Labels}}\n{{json .NetworkSettings.Networks}}', postgres,
    ], timeout=5, text=True)
    labels, networks = map(json.loads, raw.splitlines())
    project = labels[PROJECT]
    run = labels[RUN]
    network = networks[f'{project}_default']['NetworkID']
    if (labels.get('com.docker.compose.service') != 'postgres'
            or not re.fullmatch('[a-f0-9]{32}', run)
            or not re.fullmatch('[a-f0-9]{64}', network)):
        raise ValueError('Invalid backend network')
    return project, run, network


def wait_for_browser(docker, name):
    address = subprocess.check_output([*docker, 'port', name, '3000/tcp'],
                                      text=True, timeout=5).strip()
    if not re.fullmatch(r'127\.0\.0\.1:[1-9][0-9]{0,4}', address):
        raise ValueError('Missing local DbGate port')
    deadline = time.monotonic() + 30
    while time.monotonic() < deadline:
        connection = HTTPConnection(address, timeout=1)
        try:
            connection.request('GET', '/')
            if connection.getresponse().status == 200:
                print(f'DbGate: http://{address}/', flush=True)
                return
        except (OSError, HTTPException):
            pass
        finally:
            connection.close()
        time.sleep(0.2)
    raise TimeoutError('DbGate did not become ready')


def launch(target):
    endpoint, postgres = target.read_text().splitlines()
    if not endpoint.startswith('unix:///') or not re.fullmatch('[a-f0-9]{64}', postgres):
        raise ValueError('Invalid local PostgreSQL target')
    docker = ['docker', '--host', endpoint]
    project, run, network = stack_network(docker, postgres)
    name = f'situate-dbgate-{secrets.token_hex(12)}'
    print('Starting DbGate…', flush=True)
    try:
        # The backend supervisor also owns this container and removes it before its network.
        subprocess.run([
            *docker, 'run', '--detach', '--name', name, '--network', network,
            '--label', f'{PROJECT}={project}', '--label', f'{RUN}={run}',
            '--publish', '127.0.0.1::3000', '--tmpfs', '/root/.dbgate',
            '--security-opt', 'no-new-privileges', '--cap-drop', 'ALL',
            '-e', 'USAGE_ANALYTICS=false', '-e', 'CONNECTIONS=local',
            '-e', 'SINGLE_CONNECTION=local', '-e', 'SINGLE_DATABASE=situate',
            '-e', 'ENGINE_local=postgres@dbgate-plugin-postgres',
            '-e', 'SERVER_local=postgres', '-e', 'DATABASE_local=situate',
            '-e', 'USER_local=situate', '-e', 'PASSWORD_local=local-only',
            '-e', 'READONLY_local=1', IMAGE,
        ], check=True, stdout=subprocess.DEVNULL)
        wait_for_browser(docker, name)
        status = subprocess.check_output([*docker, 'wait', name], text=True).strip()
        if status not in ('0', '143', '137'):
            raise RuntimeError(f'DbGate exited with status {status}')
    finally:
        subprocess.run([*docker, 'rm', '-f', name], stdout=subprocess.DEVNULL,
                       check=True, timeout=3)


if __name__ == '__main__':
    signal.signal(signal.SIGTERM, signal.default_int_handler)
    try:
        launch(Path(sys.argv[1]))
    except KeyboardInterrupt:
        pass
    except (OSError, ValueError, KeyError, RuntimeError, subprocess.SubprocessError) as error:
        sys.exit(f'Could not run DbGate: {error}')
