"""Pinned SSH transport and observations for prequalified application slots."""

from contextlib import contextmanager
import hashlib
import json
import select
from ipaddress import ip_address
from pathlib import Path
import shlex
import subprocess
import sys
import tempfile

from rollout import Refused, require

HERE = Path(__file__).resolve().parent
sys.path.append(str(HERE.parents[1] / 'backend'))
import preflight as pf
from host import runtime

ROOT = '/opt/situate-rollout/infrastructure'
APP = ROOT + '/production/blue-green/app/app.py'
STATE = ROOT + '/production/blue-green/state/origin.py'
PYTHON = ('sudo', '-n', 'python3', '-IB')
RECORD = '/var/lib/situate-app/deployment.json'


def target(value):
    data = pf.parse_json(value.encode())
    pf.fields(data, 'deployment target', 'balancer', 'ipv4', 'ipv6', 'network', 'state', 'apps',
              'publication_volume', 'backend_volume', 'pg_system_id', 'database_oid', 'namespace')
    require(isinstance(data['apps'], list) and len(data['apps']) == 2, 'Expected two application slots.')
    nodes = [data['state'], *data['apps']]
    for node in nodes:
        pf.fields(node, 'server', 'id', 'ip', 'key')
        require(pf.positive_int(node['id']) and isinstance(node['ip'], str)
                and ip_address(node['ip']).version == 4
                and pf.matches(node['key'], r'ssh-ed25519 [A-Za-z0-9+/]{68}'), 'Invalid server pin.')
    for field in ('id', 'ip', 'key'):
        require(len({node[field] for node in nodes}) == 3, 'Server pins must be distinct.')
    require(all(pf.positive_int(data[k]) for k in ('balancer', 'network', 'publication_volume', 'backend_volume'))
            and data['publication_volume'] != data['backend_volume']
            and pf.matches(data['pg_system_id'], pf.DECIMAL_ID) and pf.matches(data['database_oid'], pf.DECIMAL_ID)
            and pf.matches(data['namespace'], pf.HEX_256), 'Invalid state binding.')
    for field, version in [('ipv4', 4), ('ipv6', 6)]:
        require(isinstance(data[field], str) and ip_address(data[field]).version == version
                and '%' not in data[field], 'Unexpected balancer address.')
    return data


class Hosts:
    def __init__(self, config, key):
        self.config = config
        self.lease = None
        self.key = key
        self.state = config['state']['id']
        self.nodes = {node['id']: node for node in [config['state'], *config['apps']]}
        self.slots = set(self.nodes) - {self.state}

    def verify(self, balancer):
        c = self.config
        private = balancer.verify(c['ipv4'], c['ipv6'], {k: v['ip'] for k, v in self.nodes.items()},
                                  self.state, {c['publication_volume']: 'publication', c['backend_volume']: 'backend'})
        script = """import json,sys
from pathlib import Path
config = json.loads(Path('/etc/situate-app/app.json').read_bytes())
if [config[k] for k in ('APP_IP','LB_IP','STATE_IP')] != sys.argv[1:]:
    sys.exit(1)"""
        for slot in self.slots:
            self.remote(slot, *PYTHON, '-c', script, private[slot], private['balancer'], private[self.state])

    @contextmanager
    def ssh(self, server, command):
        node = self.nodes[server]
        with tempfile.TemporaryDirectory() as directory:
            identity = Path(directory) / 'identity'
            hosts = Path(directory) / 'known_hosts'
            identity.write_text(self.key.strip() + '\n')
            identity.chmod(0o600)
            hosts.write_text(node['ip'] + ' ' + node['key'] + '\n')
            args = ['/usr/bin/ssh', '-F', '/dev/null', '-T', '-o', 'IdentitiesOnly=yes',
                    '-o', 'BatchMode=yes', '-o', 'ConnectTimeout=12', '-o', 'StrictHostKeyChecking=yes',
                    '-o', 'GlobalKnownHostsFile=/dev/null', '-o', f'UserKnownHostsFile={hosts}',
                    '-i', str(identity), 'situate-ops@' + node['ip'], shlex.join(command)]
            yield args

    def remote(self, server, *command, data=None, timeout=160):
        with self.ssh(server, command) as args:
            try:
                return subprocess.run(args, input=data or b'', check=True, stdout=subprocess.PIPE,
                                      stderr=subprocess.DEVNULL, env={'PATH': '/usr/bin:/bin'},
                                      timeout=timeout).stdout.strip()
            except (OSError, subprocess.SubprocessError):
                raise Refused('SSH operation unconfirmed. Inspect the host and target set before retrying.') from None

    @contextmanager
    def channel(self, server, *command, exit_timeout=15):
        with self.ssh(server, command) as args:
            with subprocess.Popen(args, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                                  env={'PATH': '/usr/bin:/bin'}, bufsize=0) as process:
                def confirm(message=None, timeout=30):
                    if message is not None:
                        data = message.encode() + b'\n'
                        try:
                            require(process.stdin.write(data) == len(data), 'Incomplete SSH command.')
                        except BrokenPipeError:
                            raise Refused('SSH channel closed.') from None
                    ready, _, _ = select.select([process.stdout], [], [], timeout)
                    require(ready and process.stdout.readline(4) == b'ok\n', 'Remote host did not confirm the operation.')
                try:
                    confirm()
                    yield confirm
                    process.stdin.close()
                    require(process.wait(timeout=exit_timeout) == 0, 'Remote operation failed.')
                finally:
                    if process.poll() is None:
                        process.kill()

    @contextmanager
    def fence(self):
        with self.channel(self.state, *PYTHON, '-c', (HERE / 'lease.py').read_text(), STATE) as confirm:
            self.lease = confirm
            try:
                yield
                self.assert_fenced()
            finally:
                self.lease = None

    def assert_fenced(self):
        if self.lease is None:
            raise RuntimeError('No publication lock.')
        try:
            self.lease('ping')
        except (Refused, OSError):
            raise RuntimeError('Publication lock lost. Reconcile before continuing.') from None

    def downloads(self):
        return self.channel(self.state, 'python3', '-IB', '-c', (HERE / 'public_probe.py').read_text(),
                            'download', self.config['ipv4'], self.config['ipv6'], self.evidence['downloadSha256'])

    def files(self, server, pairs):
        for source, installed in pairs:
            expected = hashlib.sha256(source.read_bytes()).hexdigest().encode()
            actual = self.remote(server, 'sudo', '-n', 'sha256sum', '--', installed)
            require(actual.split(b' ', 1)[0] == expected, 'Qualify and install the matching host files first.')

    def check_origin(self):
        installed = '/usr/local/lib/situate/'
        immutable = HERE.parent / 'immutable'
        pairs = [(immutable / name, installed + name)
                 for name in ('qualification-nginx.conf', 'website.py', 'website_content.py',
                              'verify-state.py', 'state.sh')]
        pairs.extend((HERE.parents[1] / 'backend' / name, installed + name)
                     for name in ('host/runtime.py', 'preflight.py'))
        pairs.extend([(HERE / 'state/serving.conf', '/etc/systemd/system/situate-serving.service.d/serving.conf'),
                      (HERE / 'state/situate-postgres.service', '/etc/systemd/system/situate-postgres.service')])
        pairs.append((HERE.parents[1] / 'releases/remote.py', installed + 'release_storage.py'))
        pairs.extend((HERE / 'state' / name, str(Path(STATE).parent / name))
                     for name in ('origin.py', 'compose.yaml', 'postgres.yaml', 'Caddyfile'))
        pairs.append((HERE.parents[2] / 'services/backend/src/catalog.sql', installed + 'host/catalog.sql'))
        self.files(self.state, pairs)
        self.remote(self.state, 'sudo', '-n', installed + 'state.sh', 'writable')
        volume = self.remote(self.state, 'sudo', '-n', 'cat', '/run/situate-state/volume')
        require(volume == str(self.config['publication_volume']).encode(), 'Incorrect publication mount.')
        self.evidence = self.publication()

    def publication(self):
        # Only the state host can inspect both publisher journals and the protected trees.
        lock = ('flock', '-n', '/run/situate-state/lock')
        if self.lease is not None:
            self.assert_fenced()
            lock = ()
        result = self.remote(self.state, 'sudo', '-n', *lock, 'python3', '-B',
                             '/usr/local/lib/situate/verify-state.py', '--evidence', timeout=300)
        evidence = pf.parse_json(result)
        require(all(pf.matches(evidence[name], pf.HEX_256) for name in
                    ('siteSha256', 'downloadSha256', 'updateSha256', 'updaterSha256', 'signatureSha256')),
                'Invalid publication evidence.')
        return evidence

    def database(self):
        script = """import json,sys
sys.path[:0] = ['/usr/local/lib/situate', '/usr/local/lib/situate/host']
import runtime
runtime.mounted(sys.argv[1])
print(json.dumps(runtime.store(runtime.container('postgres'))))"""
        info = pf.parse_json(self.remote(self.state, *PYTHON, '-c', script, str(self.config['backend_volume'])))
        require(all(self.config[name] == info[name] for name in ('namespace', 'pg_system_id', 'database_oid')),
                'Unexpected PostgreSQL identity.')
        pf.observed_format(info, 'running store')
        return info

    def installed(self, server):
        require(server in self.slots, 'Not an application VM.')
        record = pf.parse_json(self.remote(server, 'sudo', '-n', 'cat', RECORD))
        require(pf.matches(record['digest'], pf.DIGEST), 'Unknown serving digest.')
        cid = record['ids']['backend']
        require(pf.matches(cid, pf.HEX_256), 'Unknown serving container.')
        image = pf.IMAGE + '@' + record['digest']
        actual = self.remote(server, 'sudo', '-n', 'docker', 'inspect', '-f',
                             '{{.State.Running}} {{.Config.Image}}', cid)
        require(actual == ('true ' + image).encode(), 'Running image does not match the host journal.')
        return image

    def probe(self, server, image):
        require(self.installed(server) == image, 'Application image changed.')
        self.remote(server, *PYTHON, APP, 'probe')

    def reload(self):
        self.assert_fenced()
        self.lease(json.dumps((HERE.parent / 'docker/nginx.conf').read_text()), timeout=160)

    def stage(self, server, review):
        require(server in self.slots, 'Not an application VM.')
        require(runtime.ingress_scope() in (runtime.SYNC_SCOPE, runtime.ADMIN_SCOPE),
                'Review changed backend ingress before staging.')
        pairs = [(HERE / 'app' / name, str(Path(APP).parent / name)) for name in ('app.py', 'compose.yaml', 'Caddyfile')]
        pairs.extend((HERE.parents[1] / 'backend/host' / name, ROOT + '/backend/host/' + name)
                     for name in ('Caddyfile', 'sync.caddy'))
        pairs.append((HERE / 'app/situate-tunnel@.service', '/etc/systemd/system/situate-tunnel@.service'))
        self.files(server, pairs)
        image = review['image_ref']
        require(pf.matches(image, pf.IMAGE_REF), 'Unexpected candidate image.')
        self.remote(server, 'sudo', '-n', 'docker', 'pull', '--platform=linux/amd64', image, timeout=600)
        identity = self.remote(server, 'sudo', '-n', 'docker', 'image', 'inspect', '-f',
                               '{{.Id}} {{.Os}}/{{.Architecture}}', image)
        # Docker reports the verified manifest digest with containerd, the config ID with classic storage.
        image_id, _, platform = identity.decode().partition(' ')
        require(platform == 'linux/amd64' and image_id in (review['qualification']['image_id'], pf.image_digest(image)),
                'Unexpected candidate image ID or platform.')
        self.assert_fenced()
        if self.remote(server, *PYTHON, '-c', f'import os; print(os.path.lexists("{RECORD}"))') == b'True':
            self.remote(server, *PYTHON, APP, 'retire')
        self.remote(server, *PYTHON, APP, 'stage', image.split('@')[1], timeout=300)

    def drain(self, server, finish=None):
        self.assert_fenced()
        require(server in self.slots, 'Not an application VM.')
        with self.channel(server, *PYTHON, APP, 'drain', exit_timeout=1200):
            if finish is not None:
                finish('draining', timeout=300)

    def public(self):
        # The state VM has both address families even when the Actions runner does not.
        self.remote(self.state, 'python3', '-IB', '-', self.config['ipv4'], self.config['ipv6'],
                    self.evidence['downloadSha256'], self.evidence['updateSha256'],
                    data=(HERE / 'public_probe.py').read_bytes())
