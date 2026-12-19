"""Open DbGate on the running development backend's private Docker network."""

import json
import os
import re
import secrets
import signal
import stat
import subprocess
import sys
import time
from http.client import HTTPConnection, HTTPException
from pathlib import Path

IMAGE = 'dbgate/dbgate:7.3.7@sha256:098af65d331385ccb4df54b328284a12f0b8083c2594e3dd041a6b27b699875f'
PROJECT = 'com.docker.compose.project'
RUN = 'org.getsituate.sync.run'


def read_target(target):
    directory = target.parent
    if (not target.is_absolute() or '..' in target.parts or target.name != 'postgres'
            or not re.fullmatch(r'situate-sync-[a-zA-Z0-9]{6,}', directory.name)):
        raise ValueError('Invalid backend target path')
    parent = os.open(directory, os.O_DIRECTORY | os.O_NOFOLLOW)
    try:
        info = os.fstat(parent)
        if info.st_uid != os.getuid() or info.st_mode & 0o077:
            raise ValueError('Expected a private backend directory')
        fd = os.open('postgres', os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK, dir_fd=parent)
        with os.fdopen(fd, 'rb') as receipt:
            info = os.fstat(fd)
            if (not stat.S_ISREG(info.st_mode) or info.st_uid != os.getuid()
                    or info.st_mode & 0o077 or info.st_size > 4096):
                raise ValueError('Expected a private backend target')
            endpoint, postgres = receipt.read(4097).decode().splitlines()
    finally:
        os.close(parent)
    if (not re.fullmatch(r'unix:///[^\x00-\x1f\x7f]+', endpoint)
            or not re.fullmatch('[a-f0-9]{64}', postgres)):
        raise ValueError('Invalid local PostgreSQL target')
    return endpoint, postgres


def stack_network(env, postgres):
    # Use immutable IDs: another backend run can reuse both the project and network names.
    raw = subprocess.check_output([
        'docker', 'container', 'inspect', '--format',
        '{{json .Config.Labels}}\n{{json .NetworkSettings.Networks}}\n{{json .Config.Env}}',
        '--', postgres,
    ], env=env, timeout=5, text=True)
    labels, networks, variables = map(json.loads, raw.splitlines())
    password, = [v.partition('=')[2] for v in variables if v.startswith('POSTGRES_PASSWORD=')]
    project = labels[PROJECT]
    run = labels[RUN]
    network = networks[f'{project}_default']['NetworkID']
    if (labels.get('com.docker.compose.service') != 'postgres'
            or not re.fullmatch('[a-z0-9][a-z0-9_-]{0,62}', project)
            or not re.fullmatch('[a-f0-9]{64}', password)
            or not re.fullmatch('[a-f0-9]{32}', run)
            or not re.fullmatch('[a-f0-9]{64}', network)):
        raise ValueError('Invalid backend network')
    return project, run, network, password


def wait_for_browser(env, name):
    address = subprocess.check_output(['docker', 'port', name, '3000/tcp'], env=env,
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
    endpoint, postgres = read_target(target)
    env = {'PATH': os.environ['PATH'], 'HOME': os.environ['HOME'], 'DOCKER_HOST': endpoint}
    project, run, network, password = stack_network(env, postgres)
    name = f'situate-dbgate-{secrets.token_hex(12)}'
    print('Starting DbGate…', flush=True)
    try:
        # The backend supervisor also owns this container and removes it before its network.
        subprocess.run([
            'docker', 'run', '--detach', '--name', name, '--network', network,
            '--label', f'{PROJECT}={project}', '--label', f'{RUN}={run}',
            '--publish', '127.0.0.1::3000', '--tmpfs', '/root/.dbgate',
            '--security-opt', 'no-new-privileges', '--cap-drop', 'ALL',
            '-e', 'USAGE_ANALYTICS=false', '-e', 'CONNECTIONS=local',
            '-e', 'SINGLE_CONNECTION=local', '-e', 'SINGLE_DATABASE=situate',
            '-e', 'ENGINE_local=postgres@dbgate-plugin-postgres',
            '-e', 'SERVER_local=postgres', '-e', 'DATABASE_local=situate',
            '-e', 'USER_local=situate', '-e', 'PASSWORD_local',
            '-e', 'READONLY_local=1', IMAGE,
        ], env=dict(env, PASSWORD_local=password), check=True, stdout=subprocess.DEVNULL)
        wait_for_browser(env, name)
        status = subprocess.check_output(['docker', 'wait', name], env=env, text=True).strip()
        if status not in ('0', '143', '137'):
            raise RuntimeError(f'DbGate exited with status {status}')
    finally:
        subprocess.run(['docker', 'rm', '-f', name], env=env, stdout=subprocess.DEVNULL,
                       check=True, timeout=3)


if __name__ == '__main__':
    signal.signal(signal.SIGTERM, signal.default_int_handler)
    try:
        launch(Path(sys.argv[1]))
    except KeyboardInterrupt:
        pass
    except (OSError, ValueError, KeyError, RuntimeError, subprocess.SubprocessError) as error:
        sys.exit(f'Could not run DbGate: {error}')
