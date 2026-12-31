"""Run one immutable application stack. Target membership belongs to the controller."""

import argparse
import fcntl
import ipaddress
import json
import os
from pathlib import Path
import re
import subprocess
import time


HERE = Path(__file__).resolve().parent
PRIVATE = Path('/etc/situate-app')
RUN = Path('/run/situate-app')
DATA = Path('/var/lib/situate-app')
RECORD = DATA / 'deployment.json'
SERVICES = ('backend', 'gateway', 'edge')
ENV = {'PATH': '/usr/sbin:/usr/bin:/sbin:/bin'}


def require(condition, message):
    if not condition:
        raise RuntimeError(message)


def run(*args, env=ENV, timeout=30, stdin=None):
    result = subprocess.run(args, input=stdin, env=env, text=True, capture_output=True, timeout=timeout)
    require(result.returncode == 0, f'{args[0]} failed during {args[1]}.')
    return result.stdout.strip()


def private_json(name, owner=0):
    path = PRIVATE / name
    require(path.is_file() and not path.is_symlink() and path.stat().st_uid == owner
            and not path.stat().st_mode & 0o077, f'Unsafe permissions: {name}')
    return json.loads(path.read_bytes())


def require_private_ipv4(value):
    # IPv4Address.is_private also includes loopback, link-local and documentation ranges.
    address = ipaddress.IPv4Address(value)
    first, second, _, _ = address.packed
    rfc1918 = (first == 10 or (first == 172 and 16 <= second <= 31)
               or (first == 192 and second == 168))
    require(str(address) == value and rfc1918, 'Expected private IPv4.')


def settings():
    config = private_json('app.json')
    names = {'DB_PASSWORD', 'CODE_KEY', 'PROBE_KEY'}
    addresses = {'STATE_IP', 'APP_IP', 'LB_IP'}
    require(set(config) == names | addresses and all(isinstance(v, str) for v in config.values())
            and len(set(config.values())) == len(config), 'Invalid or reused settings.')
    require(all(re.fullmatch('[a-f0-9]{64}', config[k]) for k in names), 'Invalid keys.')
    for key in addresses:
        require_private_ipv4(config[key])
    require(private_json('hosted.json', 65532)['trusted_peer'] == '127.0.0.1', 'Unexpected ingress peer.')
    return config


def gateway_config():
    # Keep both route allowlists owned by the existing ingress. Only placement changes.
    source = (HERE / '../../../backend/host/Caddyfile').read_text()
    upstream = re.search(r'(?m)^\(upstream\) \{\n\treverse_proxy ([0-9.]+):8080 \{$', source)
    require(upstream and source.count('reverse_proxy') == 1, 'Review changed gateway upstream.')
    require_private_ipv4(upstream[1])
    for old, new in [(f'{upstream[1]}:8080', '127.0.0.1:18081'),
                     ('https://127.0.0.1:9443 {', 'https://127.0.0.1:25443 {\n\tbind 127.0.0.1')]:
        require(source.count(old) == 1, 'Review changed gateway bindings.')
        source = source.replace(old, new)
    return source


def prepare():
    for name in ('socket', 'gate'):
        (RUN / name).mkdir(exist_ok=True)
    require(not (RUN / 'gate/admitted').exists(), 'Unexpected private admission.')
    (RUN / 'gate/public').touch()
    (RUN / 'gateway.caddy').write_text(gateway_config())


def tunnel(config):
    unit = 'situate-tunnel@' + config['STATE_IP'] + '.service'
    run('systemctl', 'is-active', '--quiet', unit)
    require(curl('http://127.0.0.1:18080/healthz', '-f') == 'ok', 'Origin unavailable.')


def start_tunnel(config):
    prepare()
    run('systemctl', 'start', 'situate-tunnel@' + config['STATE_IP'] + '.service')
    wait_for(lambda: tunnel(config))


def curl(url, *options, stdin=None):
    return run('curl', '-q', '--noproxy', '*', '-sS', '--max-time', '8', *options, url, stdin=stdin)


def probe(config):
    tunnel(config)
    ca = DATA / 'gateway/caddy/pki/authorities/local/root.crt'
    status = ('-o', '/dev/null', '-w', '%{http_code}')
    for path, key, expected in [('healthz', False, '403'), ('healthz', True, '200'), ('readyz', True, '200')]:
        header = 'X-Situate-Probe: ' + config['PROBE_KEY'] + '\n' if key else ''
        actual = curl('https://127.0.0.1:25443/' + path, '--cacert', ca, '-H', '@-', *status, stdin=header)
        require(actual == expected, 'Private gateway probe failed.')

    def get(host, path, *options, scheme='https'):
        port = 443 if scheme == 'https' else 80
        return curl(f'{scheme}://{host}{path}', '--resolve', f'{host}:{port}:127.0.0.1', *options)

    apex = 'getsituate.com'
    for scheme in ('http', 'https'):
        require(get(apex, '/healthz', '-f', scheme=scheme) == 'ok', 'Edge health check failed.')
    require(get(apex, '/', *status) == '200', 'Website unavailable.')
    for feed in ('download', 'update'):
        require(json.loads(get(apex, f'/releases/current/{feed}.json', '-f')).get('version'), 'Missing feed.')
    for name in ('www', 'reboot'):
        require(get(name + '.' + apex, '/check', '-o', '/dev/null', '-w', '%{http_code} %{redirect_url}')
                == '301 https://getsituate.com/check', 'Unexpected website redirect.')
    for name in ('admin', 'sync'):
        host = name + '.' + apex
        require(get(host, '/readyz', *status) == '404' and get(host, '/', *status, scheme='http') == '404',
                'Unexpected probe or HTTP access.')
    require(get('sync.' + apex, '/v1/sync/events', *status, '-H', 'X-Situate-Admin: 1',
                '-H', 'X-Situate-Source: invalid') == '401', 'Unexpected sync admission.')
    require(get('admin.' + apex, '/v1/sync/events', *status) == '404', 'Unexpected admin admission.')


def wait_for(check, seconds=60):
    deadline = time.monotonic() + seconds
    while True:
        try:
            check()
            return
        except RuntimeError:
            if time.monotonic() >= deadline:
                raise
            time.sleep(2)


def stage(config, digest):
    require(re.fullmatch('sha256:[a-f0-9]{64}', digest), 'Expected a backend digest.')
    require(not RECORD.exists() and not RECORD.with_suffix('.tmp').exists(), 'Host already staged.')
    env = {**ENV, **config, 'BACKEND_DIGEST': digest}

    def compose(*args):
        return run('docker', 'compose', '--env-file', '/dev/null', '-f', HERE / 'compose.yaml', *args, env=env)

    require(not compose('ps', '--all', '--quiet'), 'Existing app containers.')
    start_tunnel(config)
    compose('up', '--detach', '--pull', 'never', '--no-build', '--no-recreate')
    ids = {service: compose('ps', '--all', '--quiet', service) for service in SERVICES}
    deployment = {'digest': digest, 'ids': ids, 'drained': False}
    save(deployment)
    return deployment


def save(deployment):
    pending = RECORD.with_suffix('.tmp')
    with pending.open('x') as target:
        json.dump(deployment, target)
    pending.replace(RECORD)


def check_state(deployment, expected):
    ids = deployment['ids']
    require(set(ids) == set(SERVICES) and len(set(ids.values())) == len(SERVICES), 'Invalid deployment.')
    for service, identifier in ids.items():
        require(re.fullmatch('[a-f0-9]{64}', identifier), 'Invalid container ID.')
        template = ('{{index .Config.Labels "com.docker.compose.project"}} '
                    '{{index .Config.Labels "com.docker.compose.service"}} '
                    '{{.State.Status}} {{.State.ExitCode}}')
        identity = f'situate-app {service} {expected}'
        if service == 'backend':
            template += ' {{.Config.Image}}'
            identity += ' ghcr.io/getsituate/situate-backend@' + deployment['digest']
        actual = run('docker', 'inspect', '-f', template, identifier)
        require(actual == identity, f'Unexpected {service} identity or state.')


def retire(deployment):
    require(deployment['drained'] is True, 'Drain before retirement.')
    check_state(deployment, 'exited 0')
    run('docker', 'rm', *deployment['ids'].values())
    RECORD.unlink()


def drain(deployment):
    ids = deployment['ids']
    check_state(deployment, 'running 0')
    run('docker', 'kill', '--signal=TERM', ids['edge'])
    # An idle stream must not hold the edge open, but uploads still need both upstreams.
    run('docker', 'kill', '--signal=USR1', ids['backend'])
    # Allow the controller to resume the last download while the edge drains.
    print('ok', flush=True)
    deadline = time.monotonic() + 900
    for service in ('edge', 'gateway', 'backend'):
        if service != 'edge':
            run('docker', 'kill', '--signal=TERM', ids[service])
        remaining = deadline - time.monotonic()
        require(remaining > 0 and run('docker', 'wait', ids[service], timeout=remaining) == '0',
                f'{service} did not drain cleanly.')
    check_state(deployment, 'exited 0')
    deployment['drained'] = True
    save(deployment)


def main():
    parser = argparse.ArgumentParser()
    commands = parser.add_subparsers(dest='operation', required=True)
    commands.add_parser('stage').add_argument('digest')
    for name in ('probe', 'drain', 'restart', 'retire'):
        commands.add_parser(name)
    args = parser.parse_args()
    os.umask(0o077)
    DATA.mkdir(exist_ok=True)
    RUN.mkdir(exist_ok=True)
    with (RUN / 'lock').open('a') as lock:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        if args.operation == 'stage':
            config = settings()
            deployment = stage(config, args.digest)
        else:
            deployment = json.loads(RECORD.read_bytes())
            if args.operation == 'drain':
                return drain(deployment)
            if args.operation == 'retire':
                return retire(deployment)
            config = settings()
            if args.operation == 'restart':
                require(deployment['drained'] is True, 'Expected a drained stack.')
                check_state(deployment, 'exited 0')
                deployment['drained'] = False
                save(deployment)
                start_tunnel(config)
                for service in SERVICES:
                    run('docker', 'start', deployment['ids'][service])
        check_state(deployment, 'running 0')
        wait_for(lambda: probe(config))


if __name__ == '__main__':
    try:
        main()
    except (OSError, ValueError, TypeError, KeyError, subprocess.TimeoutExpired):
        raise SystemExit('App operation failed. Reconcile the host before continuing.') from None
    except RuntimeError as error:
        raise SystemExit(str(error)) from None
