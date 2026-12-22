#!/usr/bin/env python3
"""Qualify an immutable snapshot using temporary hosts and synthetic data."""
import base64
from dataclasses import asdict
import hashlib
import http.client
import ipaddress
import json
import os
from pathlib import Path
import re
import secrets
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.request

from api_rollout import (DIGEST_KEYS, RECORD_TYPES, Handoff, HandoffError, HetznerHandoff,
                         Observation, rehearsal_zone, server_addresses)
from rehearsal_fixture import fixtures, make_release, seed, update, receipt, transfer
from website_content import line, send_line


BASE_IMAGE = 161547269  # Ubuntu 24.04 amd64 in the Hetzner system-image catalog.
LOCATION = 'nbg1'
APEX = 'getsituate.com'
ROOT = Path(__file__).resolve().parents[3]
HERE = Path(__file__).resolve().parent
STATE = 'sudo -n /usr/local/lib/situate/state.sh'
SERVICE = 'situate-serving.service'
MOUNT = '/srv/situate-state'
CHECKPOINT_FILE = '/var/lib/situate-rehearsal-handoff.json'
MIN_ENV = {key: os.environ[key] for key in ('HOME', 'TMPDIR') if key in os.environ}
MIN_ENV['PATH'] = '/usr/bin:/bin:/usr/sbin:/sbin'


class RehearsalError(Exception):
    pass


class CheckpointReached(Exception):
    pass


def require(condition, message):
    if not condition:
        raise RehearsalError(message)


def qualification_node():
    node = Path(os.environ.get('SITUATE_QUALIFICATION_NODE') or
                Path(os.environ.get('VOLTA_HOME') or Path.home() / '.volta') / 'bin/node')
    require(node.is_absolute(), 'Expected an absolute Node executable for enrollment.')
    return str(node)


def run(args, *, data=None, seconds=120, allowed=(0,)):
    result = subprocess.run(args, input=data, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                            env=MIN_ENV, cwd=ROOT, timeout=seconds, check=False)
    if result.returncode not in allowed:
        # Never relay cloud-init contents, shell output or key material on failure.
        raise RehearsalError(f'{args[0]} failed (exit {result.returncode}).')
    return result


def retry(check, label, attempts=45, interval=3):
    for i in range(attempts):
        try:
            return check()
        except (OSError, RehearsalError, ValueError, http.client.HTTPException):
            if i + 1 == attempts:
                raise RehearsalError(f'Timed out waiting for {label}.') from None
            time.sleep(interval)


class Cloud:
    collections = {'servers': 'servers', 'volumes': 'volumes', 'firewalls': 'firewalls',
                   'primary_ips': 'primary_ips', 'images': 'images', 'zones': 'zones',
                   'networks': 'networks', 'floating_ips': 'floating_ips', 'load_balancers': 'load_balancers',
                   'ssh_keys': 'ssh_keys'}

    def __init__(self, token, scope):
        require(bool(token and token.strip()), 'Configure the isolated Hetzner token.')
        self.token = token
        self.scope = scope
        self.opener = urllib.request.build_opener(urllib.request.ProxyHandler({}), NoRedirect())

    def call(self, method, path, payload=None, missing=False):
        headers = {'Authorization': f'Bearer {self.token}', 'Content-Type': 'application/json'}
        request = urllib.request.Request(f'https://api.hetzner.cloud/v1/{path}', method=method,
                                         headers=headers, data=None if payload is None else json.dumps(payload).encode())
        try:
            if method == 'GET':
                for attempt in range(3):
                    try:
                        with self.opener.open(request, timeout=20) as response:
                            body = response.read(2_000_001)
                        break
                    except urllib.error.HTTPError:
                        raise
                    except (OSError, http.client.HTTPException):
                        if attempt == 2:
                            raise
                        time.sleep(2)
            else:
                with self.opener.open(request, timeout=30) as response:
                    body = response.read(2_000_001)
        except urllib.error.HTTPError as error:
            if missing and error.code == 404:
                return None
            try:
                code = json.loads(error.read(8192)).get('error', {}).get('code', '')
            except (ValueError, AttributeError):
                code = ''
            if not isinstance(code, str) or not re.fullmatch('[a-z_]{1,64}', code):
                code = 'provider_error'
            raise RehearsalError(f'Hetzner {method} {path.split("?")[0]}: HTTP {error.code} ({code}).') from None
        except (OSError, http.client.HTTPException) as error:
            hint = 'No mutation was retried.' if method != 'GET' else 'Read did not settle.'
            raise RehearsalError(f'Hetzner {method} {path.split("?")[0]}: {type(error).__name__}. {hint}') from None
        require(len(body) <= 2_000_000, 'Unexpectedly large provider response.')
        return json.loads(body) if body else {}

    def list(self, kind, scoped=False):
        require(kind in self.collections, 'Unexpected resource collection.')
        query = '?per_page=50'
        if kind == 'images':
            query += '&type=snapshot'
        if scoped:
            query += f'&label_selector=rehearsal%3D{self.scope}'
        result = self.call('GET', kind + query)
        require(not result.get('meta', {}).get('pagination', {}).get('next_page'), 'Refusing an unexpectedly large inventory.')
        return result[self.collections[kind]]

    def preflight(self, production=False):
        for kind in self.collections:
            require(not self.list(kind, scoped=production),
                    f'Qualification inventory is not empty ({kind}); nothing was provisioned.')
        kind = self.call('GET', 'server_types?name=cx23')['server_types']
        price = next((p for item in kind for p in item['prices'] if p['location'] == LOCATION), None)
        require(price and float(price['price_hourly']['gross']) <= 0.02, 'Test VM exceeds the permitted hourly rate.')

    def wait_action(self, action):
        action_id = action.get('id')
        require(type(action_id) is int and action_id > 0, 'Missing Hetzner action ID.')
        for _ in range(120):
            data = self.call('GET', f'actions/{action_id}')['action']
            require(data.get('id') == action_id, 'Hetzner returned a different action.')
            if data['status'] == 'success':
                return
            if data['status'] != 'running':
                command = data.get('command')
                code = (data.get('error') or {}).get('code')
                if not isinstance(command, str) or not re.fullmatch('[a-z_]{1,64}', command):
                    command = 'unknown_action'
                if not isinstance(code, str) or not re.fullmatch('[a-z_]{1,64}', code):
                    code = 'provider_error'
                raise RehearsalError(f'Hetzner action {action_id} ({command}) failed: {code}.')
            time.sleep(2)
        raise RehearsalError(f'Hetzner action {action_id} did not settle; no mutation was retried.')

    def create(self, kind, body):
        body['labels'] = {'rehearsal': self.scope}
        result = self.call('POST', kind, body)
        if result.get('action'):
            self.wait_action(result['action'])
        for action in result.get('next_actions', []):
            self.wait_action(action)
        return result[kind[:-1]]

    def action(self, kind, rid, action, payload=None):
        result = self.call('POST', f'{kind}/{rid}/actions/{action}', payload or {})
        self.wait_action(result['action'])
        return result

    def drop(self, kind, rid):
        result = self.call('DELETE', f'{kind}/{rid}', missing=True)
        if result and result.get('action'):
            self.wait_action(result['action'])

    def cleanup(self, *, production=False, keep_image=None):
        valid = {'servers': {'builder', 'old', 'new'}, 'volumes': {'publication', 'restore'},
                 'firewalls': {'builder', 'runtime'}, 'images': {'image'}, 'primary_ips': set()}
        problems = []
        keep_ids = {'images': {keep_image}} if keep_image is not None else {}
        for kind in ('servers', 'volumes', 'images', 'firewalls', 'primary_ips'):
            for row in self.list(kind, scoped=True):
                label = row.get('name') or row.get('description')
                if row.get('labels', {}).get('rehearsal') != self.scope or label not in {f'{self.scope}-{part}' for part in valid[kind]}:
                    problems.append(kind)
                    continue
                if row['id'] in keep_ids.get(kind, ()):
                    continue
                try:
                    self.drop(kind, row['id'])
                except (OSError, RehearsalError):
                    problems.append(kind)
        if not production:
            for zone in self.list('zones', scoped=True):
                if (zone.get('name') != rehearsal_zone(self.scope) or
                        zone.get('labels', {}).get('rehearsal') != self.scope):
                    problems.append('zones')
                    continue
                try:
                    self.drop('zones', zone['id'])
                except (OSError, RehearsalError):
                    problems.append('zones')
        leftovers = [kind for kind in self.collections
                     if any(row['id'] not in keep_ids.get(kind, ())
                            for row in self.list(kind, scoped=production))]
        require(not (problems or leftovers), 'Qualification cleanup is incomplete; inspect the run-scoped inventory.')


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *unused, **ignored):
        return None


def key(directory, name):
    result = directory / name
    run(['ssh-keygen', '-q', '-t', 'ed25519', '-N', '', '-f', str(result)])
    return result, result.with_suffix('.pub').read_text().strip()


class Host:
    def __init__(self, server, directory, client_key, login):
        self.id = server['id']
        self.ip = str(ipaddress.IPv4Address(server['public_net']['ipv4']['ip']))
        self.known = directory / f'known-{self.id}'
        self.key = client_key
        self.login = login

    def pin(self, public):
        self.known.write_text(f'{self.ip} {public}\n')

    def ssh_command(self, command, key=None, login=None):
        return ['ssh', '-F', '/dev/null', '-T', '-o', 'BatchMode=yes', '-o', 'IdentitiesOnly=yes',
                '-o', 'StrictHostKeyChecking=yes', '-o', f'UserKnownHostsFile={self.known}',
                '-o', 'GlobalKnownHostsFile=/dev/null', '-o', 'ConnectTimeout=4', '-i', str(key or self.key),
                f'{login or self.login}@{self.ip}', command]

    def ssh(self, command, data=None, seconds=120, key=None, login=None, allowed=(0,)):
        return run(self.ssh_command(command, key, login), data=data, seconds=seconds, allowed=allowed)

    def enroll(self, token, work):
        claim = work / f'claim-{self.id}.json'
        def proof():
            # The HMAC binds the proof to the provider instance and SSH key before SSH is trusted.
            value = run(['/usr/bin/curl', '-q', '--noproxy', '*', '--proto', '=http',
                         '-fsS', '--max-time', '3', '--max-filesize', '1024',
                         f'http://{self.ip}/.well-known/situate-host-key'], seconds=5).stdout
            claim.write_bytes(value)
            source = ('import fs from "node:fs"; import {verifiedHostKey} from '
                      '"./infrastructure/production/immutable/enrollment.mjs"; '
                      'const [path,id]=process.argv.slice(1); console.log(verifiedHostKey(JSON.parse(fs.readFileSync(path)),id,fs.readFileSync(0,"utf8")));')
            return run([qualification_node(), '--input-type=module', '-e', source, str(claim), str(self.id)], data=token.encode()).stdout.decode().strip()
        self.pin(retry(proof, 'authenticated SSH enrollment'))
        self.ssh('sudo -n passwd -l root >/dev/null && sudo -n systemctl stop situate-enrollment.path situate-enrollment.service')

    def probe(self, ca, name, path, extra=(), allowed=(0,)):
        try:
            return run(['curl', '-q', '--noproxy', '*', '--cacert', str(ca), '--resolve', f'{name}:443:{self.ip}',
                        '-fsS', '--max-time', '8', *extra, f'https://{name}{path}'], allowed=allowed)
        except RehearsalError as error:
            raise RehearsalError(f'HTTPS probe {name}{path}: {error}') from None


BAKE_PREP = r'''
set -euo pipefail
cd "$HOME/build"
sudo -n systemctl mask --now apt-daily.timer apt-daily-upgrade.timer apt-daily.service apt-daily-upgrade.service unattended-upgrades.service
sudo -n apt-get -qq update
sudo -n apt-get -y -qq purge snapd
sudo -n apt-get -y -qq --no-install-recommends --download-only install docker.io docker-compose-v2 age python3-boto3
mkdir -m700 inputs
cp /var/cache/apt/archives/*.deb inputs/
dpkg-query -W -f='${db:Status-Abbrev}\t${binary:Package}\t${Version}\n' > base.tsv
printf '%s\n' "$1" > inputs/revision
printf '%s\n' "$2" > inputs/base-image-id
python3 - <<'PY'
from pathlib import Path
import subprocess
rows = dict((line.split('\t')[1], line) for line in Path('base.tsv').read_text().splitlines())
packages = sorted(Path('inputs').glob('*.deb'))
assert packages
for deb in packages:
    def field(name):
        return subprocess.check_output(['dpkg-deb', '-f', str(deb), name], text=True).strip()
    package = field('Package')
    if field('Multi-Arch') == 'same':
        package += ':' + field('Architecture')
    rows[package] = f'ii \t{package}\t{field("Version")}'
Path('expected.tsv').write_text('\n'.join(rows.values()) + '\n')
PY
LC_ALL=C sort base.tsv | sha256sum | cut -d' ' -f1 > inputs/base-packages-sha256
LC_ALL=C sort expected.tsv | sha256sum | cut -d' ' -f1 > inputs/installed-packages-sha256
(cd inputs; sha256sum *.deb > packages.sha256; sha256sum packages.sha256 | cut -d' ' -f1 > packages-lock-sha256)
sudo -n bash infrastructure/production/immutable/bake.sh "$HOME/build/inputs" --confirm-disposable-builder
sudo -n rm -rf -- "$HOME/build"
'''


def boot_data(operator, publisher, token):
    text = (HERE / 'cloud-init.yaml.tmpl').read_text()
    values = {'OPERATOR': operator, 'PUBLISHER': publisher, 'ENROLLMENT': token}
    return re.sub(r'\b(OPERATOR|PUBLISHER|ENROLLMENT)_VALUE\b',
                  lambda match: json.dumps(values[match[1]]), text)


def firewall_rules(client, ports, offline=False):
    rules = [{'direction': 'in', 'protocol': 'tcp', 'port': str(port), 'source_ips': [client]} for port in ports]
    if offline:
        # Offline guests need only the provider's link-local metadata endpoint.
        rules += [{'direction': 'out', 'protocol': 'tcp', 'port': '80', 'destination_ips': ['169.254.169.254/32']}]
    return rules


def make_firewall(cloud, part, client, ports, offline=False):
    return cloud.create('firewalls', {'name': f'{cloud.scope}-{part}',
                                      'rules': firewall_rules(client, ports, offline)})['id']


def make_server(cloud, part, image, firewall, data):
    return cloud.create('servers', {'name': f'{cloud.scope}-{part}', 'server_type': 'cx23', 'location': LOCATION,
                                    'image': str(image), 'firewalls': [{'firewall': firewall}], 'user_data': data})


def snapshot(cloud, work, revision, firewall, operator_key, operator):
    private, public = key(work, 'builder-identity')
    data = ('#cloud-config\nssh_deletekeys: false\nssh_genkeytypes: [ed25519]\nssh_keys:\n  ed25519_private: |\n'
            + ''.join(f'    {line}\n' for line in private.read_text().splitlines())
            + f'  ed25519_public: {json.dumps(public)}\nusers:\n  - name: rehearsal\n    groups: [sudo]\n'
              '    shell: /bin/bash\n    lock_passwd: true\n    sudo: ALL=(ALL) NOPASSWD:ALL\n    ssh_authorized_keys:\n'
            + f'      - {json.dumps(operator)}\nssh_pwauth: false\ndisable_root: true\n')
    builder = Host(make_server(cloud, 'builder', BASE_IMAGE, firewall, data), work, operator_key, 'rehearsal')
    print('Builder allocated; verify pinned SSH identity.', flush=True)
    builder.pin(' '.join(public.split()[:2]))
    retry(lambda: builder.ssh('true'), 'pinned builder SSH')
    builder.ssh('cloud-init status --wait >/dev/null; rc=$?; { [ "$rc" = 0 ] || [ "$rc" = 2 ]; } && sudo -n passwd -l root >/dev/null')
    archive = run(['git', 'archive', revision, 'infrastructure/production/immutable',
                   'infrastructure/production/docker/nginx.conf', 'infrastructure/releases/remote.py',
                   'infrastructure/backend/host', 'infrastructure/backend/backend-host.py',
                   'infrastructure/backend/preflight.py', 'infrastructure/backend/backup.py',
                   'infrastructure/backend/situate-backup.timer', 'infrastructure/backend/situate-backup.service',
                   'infrastructure/backend/situate-backup-alert.service', 'services/backend/src/catalog.sql']).stdout
    builder.ssh('mkdir -m700 "$HOME/build" && tar -xf - -C "$HOME/build"', archive)
    print('Bake Ubuntu packages and container images.', flush=True)
    builder.ssh(f'bash -s -- {revision} {BASE_IMAGE}', BAKE_PREP.encode(), seconds=480)
    print('Bake complete; stop builder and capture snapshot.', flush=True)
    cloud.action('servers', builder.id, 'shutdown')
    def off():
        require(cloud.call('GET', f'servers/{builder.id}')['server']['status'] == 'off', 'Builder is not off.')
    retry(off, 'powered-off builder')
    image = cloud.action('servers', builder.id, 'create_image', {'type': 'snapshot', 'description': f'{cloud.scope}-image', 'labels': {'rehearsal': cloud.scope}})['image']['id']
    cloud.drop('servers', builder.id)
    print('Snapshot ready and builder deleted.', flush=True)
    return image


def prepare_volume(host, volume):
    command = f'''set -euo pipefail
v=/dev/disk/by-id/scsi-0HC_Volume_{volume}
udevadm settle
[[ -b $v && -z $(lsblk -dn -o FSTYPE "$v") ]]
mkfs.ext4 -q "$v"
mount "$v" /mnt
chmod 700 /mnt
umount /mnt
/usr/local/lib/situate/state.sh mount {volume}
'''
    host.ssh('sudo -n bash -s', command.encode())


def bind_and_start(host, receipt):
    digests = [receipt[key] for key in ('siteSha256', 'downloadSha256', 'updateSha256')]
    require(all(re.fullmatch('[a-f0-9]{64}', digest) for digest in digests), 'Invalid frozen fixture receipt.')
    host.ssh(f'{STATE} bind {" ".join(digests)} && sudo -n systemctl start {SERVICE}')


def activate(host, receipt, ca):
    bind_and_start(host, receipt)
    # Compose waits for nginx, but Caddy may not yet be listening on port 443.
    for attempt in range(10):
        reply = host.probe(ca, APEX, '/healthz', ('-w', '%{http_code}'), allowed=(0, 7))
        if reply.returncode == 0:
            require(reply.stdout == b'ok\n200', 'Unexpected HTTPS health response after startup.')
            if attempt:
                print(f'HTTPS ready on attempt {attempt + 1} after initial connection failure.', flush=True)
            return
        if attempt == 9:
            raise RehearsalError('HTTPS listener unavailable after startup (curl exit 7).')
        time.sleep(2)


def reboot_restored_host(host, volume, ca):
    # Only the disposable restore VM trusts this run's synthetic issuer.
    host.ssh('sudo -n tee /usr/local/share/ca-certificates/situate-fixture.crt >/dev/null && '
             'sudo -n update-ca-certificates >/dev/null', ca.read_bytes())
    host.ssh(f'{STATE} enable --confirm-publication && '
             f'sudo -n /usr/local/lib/situate/recover.py arm {host.id} {volume}')
    boot_id = 'cat /proc/sys/kernel/random/boot_id'
    before = host.ssh(boot_id).stdout
    host.ssh('sudo -n systemctl reboot', allowed=(0, 255))

    def ready():
        after = host.ssh(boot_id).stdout
        require(after != before, 'Waiting for the restored host to reboot.')
        host.ssh(f'{STATE} writable && sudo -n test -s /etc/situate/serving-boot.json && '
                 'systemctl is-active --quiet situate-serving.service')

    retry(ready, 'same-instance boot with restored storage')


def acceptance(host, ca, fixture, version, site):
    require(host.probe(ca, APEX, '/').stdout == (fixture / site / 'index.html').read_bytes(), 'Website bytes differ.')
    for path, status in (('/readyz', b'404'), ('/v1/sync/events', b'503')):
        response = host.probe(ca, f'sync.{APEX}', path, ('--no-fail', '-o', '/dev/null', '-w', '%{http_code}'))
        require(response.stdout == status, 'Unexpected sync route before backend activation.')
    for alias in (f'www.{APEX}', f'reboot.{APEX}'):
        redirect = host.probe(ca, alias, '/probe?test=1', ('-o', '/dev/null', '-w', '%{http_code} %{redirect_url}')).stdout.decode()
        require(redirect == f'301 https://{APEX}/probe?test=1', 'Wrong HTTPS redirect.')
    for path in ('download.json', 'update.json'):
        require(host.probe(ca, APEX, f'/releases/current/{path}').stdout == (fixture / version / 'metadata' / path).read_bytes(), 'Release metadata differs.')
    for artifact in ('one.dmg', 'one.tar.gz', 'one.tar.gz.sig'):
        require(host.probe(ca, APEX, f'/releases/{version}/{artifact}').stdout == (fixture / version / artifact).read_bytes(), 'Release bytes differ.')



def unregistered_rehearsal_zone(scope):
    name = rehearsal_zone(scope)
    opener = urllib.request.build_opener(urllib.request.ProxyHandler({}), NoRedirect())
    try:
        with opener.open(f'https://rdap.verisign.com/net/v1/domain/{name}', timeout=10):
            pass
    except urllib.error.HTTPError as error:
        with error:
            if error.code == 404 and error.headers.get_content_type() == 'application/rdap+json':
                return name
    raise RehearsalError('The registry did not confirm an unregistered rehearsal zone.')


def prepare_api_handoff(cloud, old, replacement, publication, image, frozen):
    old_addresses, new_addresses = (
        server_addresses(cloud.call('GET', f'servers/{host.id}')['server'])
        for host in (old, replacement)
    )
    zone = cloud.create('zones', {'name': unregistered_rehearsal_zone(cloud.scope), 'mode': 'primary',
                                 'rrsets': [{'name': '@', 'type': kind, 'ttl': 60,
                                             'records': [{'value': value}]}
                                            for kind, value in zip(RECORD_TYPES, old_addresses)]})['id']
    proof = Handoff(cloud.scope, old.id, replacement.id, publication, zone, image,
                    old_addresses, new_addresses, tuple(frozen[key] for key in DIGEST_KEYS))
    require(HetznerHandoff(cloud, proof).observe() == Observation(old.id, old_addresses),
            'The rehearsal does not start with the old host and both old routes.')
    return proof


def advance_handoff(cloud, old, replacement, proof, ca, fixture, allowed):
    def accept():
        acceptance(replacement, ca, fixture, '1.2.3', 'site')

    def verify_fenced():
        old.ssh(f'{STATE} fenced')

    def verify_candidate(expected):
        # Only a completely unmounted candidate can be prepared after an interrupted attach.
        if replacement.ssh(f'{STATE} fenced', allowed=(0, 1)).returncode == 0:
            replacement.ssh(f'{STATE} mount {proof.volume}')
            activate(replacement, expected, ca)
        actual = receipt(replacement, True)
        require(all(actual[key] == value for key, value in expected.items()),
                'Candidate does not contain the frozen publication.')
        accept()

    def verify_routed(routes):
        # The test zone is deliberately undelegated. Check the RRSet targets and probe the host with test TLS.
        require(routes == tuple(proof.candidate_addresses), 'Rehearsal does not route both records to the candidate.')
        accept()

    step = HetznerHandoff(cloud, proof).advance(verify_fenced, verify_candidate, verify_routed, allowed=allowed)
    print(f'Direct API handoff: {step}.', flush=True)
    return step


def runner_ipv4():
    public_ip = run(['curl', '-q', '-4fsS', '--max-time', '10', 'https://api.ipify.org']).stdout.decode().strip()
    client = ipaddress.IPv4Address(public_ip)
    require(client.is_global, 'Expected a public runner IPv4 address.')
    return f'{client}/32'


def checkpoint_key(work):
    private = work / 'checkpoint-operator'
    stored = os.environ.get('HOSTING_REHEARSAL_CHECKPOINT_KEY', '').strip()
    require(stored.startswith('-----BEGIN OPENSSH PRIVATE KEY-----\n') and
            stored.endswith('\n-----END OPENSSH PRIVATE KEY-----') and len(stored) <= 8192,
            'Configure the dedicated rehearsal operator key.')
    private.write_text(stored + '\n')
    private.chmod(0o600)
    public = run(['ssh-keygen', '-y', '-P', '', '-f', str(private)]).stdout.decode().strip()
    require(public.startswith('ssh-ed25519 '), 'Expected a dedicated Ed25519 rehearsal operator key.')
    return private, public


def identity_tag(public_key):
    kind, key = public_key.split()
    require(kind == 'ssh-ed25519', 'Expected a verified Ed25519 host key.')
    return base64.urlsafe_b64encode(hashlib.sha256(base64.b64decode(key, validate=True)).digest()).decode().rstrip('=')


def retain_handoff(cloud, old, replacement, proof, revision, ca):
    for host in (old, replacement):
        public = ' '.join(host.known.read_text().split()[1:])
        cloud.call('PUT', f'servers/{host.id}', {'labels': {'rehearsal': cloud.scope, 'identity': identity_tag(public)}})
    bundle = json.dumps({'proof': asdict(proof), 'revision': revision, 'ca': ca.read_text()}).encode()
    old.ssh(f"sudo -n sh -ec 'umask 077; set -C; cat > {CHECKPOINT_FILE}; sync -f {CHECKPOINT_FILE}'", data=bundle)


def resume_host(server, work, private):
    host = Host(server, work, private, 'situate-ops')
    expected = server['labels'].get('identity')
    require(isinstance(expected, str) and re.fullmatch(r'[A-Za-z0-9_-]{43}', expected), 'Missing verified host key fingerprint.')
    result = run(['ssh-keyscan', '-T', '5', '-t', 'ed25519', host.ip], seconds=8).stdout.decode().splitlines()
    peers = [line.split() for line in result if line and not line.startswith('#')]
    require(len(peers) == 1 and len(peers[0]) == 3 and peers[0][0] == host.ip, 'Unexpected SSH host identity.')
    public = ' '.join(peers[0][1:])
    require(secrets.compare_digest(identity_tag(public), expected), 'The host key differs from the enrolled identity.')
    host.pin(public)
    return host


def require_rehearsal_primary_ips(rows, servers):
    expected = {(server['public_net'][kind]['id'], server['id'], kind)
                for server in servers for kind in ('ipv4', 'ipv6')}
    observed = {(row['id'], row['assignee_id'], row['type']) for row in rows
                if row.get('assignee_type') == 'server' and row.get('auto_delete') is True}
    require(observed == expected and len(rows) == len(expected),
            'Unexpected test project inventory (primary_ips); no recovery mutation was attempted.')


def allow_rehearsal_runner(cloud, firewall_id, client):
    rules = firewall_rules(client, [22, 80, 443], offline=True)
    response = cloud.call('POST', f'firewalls/{firewall_id}/actions/set_rules', {'rules': rules})
    require(isinstance(response.get('actions'), list), 'Missing firewall action acknowledgment.')
    for action in response['actions']:
        cloud.wait_action(action)


def resume_api_handoff(cloud, work, revision, mode):
    names = {
        'servers': {f'{cloud.scope}-old', f'{cloud.scope}-new'},
        'volumes': {f'{cloud.scope}-publication'},
        'zones': {rehearsal_zone(cloud.scope)},
        'firewalls': {f'{cloud.scope}-builder', f'{cloud.scope}-runtime'},
        'images': {f'{cloud.scope}-image'},
    }
    by_name = {}
    for kind in cloud.collections:
        rows = cloud.list(kind)
        if kind == 'primary_ips':
            require_rehearsal_primary_ips(rows, [by_name[name] for name in names['servers']])
            continue
        identifiers = [row.get('name') or row.get('description') for row in rows]
        require(set(identifiers) == names.get(kind, set()) and len(identifiers) == len(set(identifiers)) and
                all(row.get('labels', {}).get('rehearsal') == cloud.scope for row in rows),
                f'Unexpected test project inventory ({kind}); no recovery mutation was attempted.')
        by_name.update(zip(identifiers, rows))
    private, _ = checkpoint_key(work)
    firewall = by_name[f'{cloud.scope}-runtime']
    allow_rehearsal_runner(cloud, firewall['id'], runner_ipv4())
    old, replacement = (retry(lambda: resume_host(by_name[f'{cloud.scope}-{part}'], work, private),
                              'the enrolled host on the isolated firewall', attempts=5)
                        for part in ('old', 'new'))
    raw = old.ssh(f'sudo -n head -c 8193 {CHECKPOINT_FILE}').stdout
    require(len(raw) <= 8192, 'Oversized rehearsal handoff receipt.')
    bundle = json.loads(raw)
    proof = Handoff(**bundle['proof'])
    require(proof.old == old.id and proof.candidate == replacement.id and bundle['revision'] == revision,
            'The handoff receipt does not match the reviewed revision and the enrolled hosts.')
    ca = work / 'ca.crt'
    ca.write_text(bundle['ca'])
    fixture = work / 'fixtures'
    (fixture / 'site').mkdir(parents=True)
    (fixture / 'site' / 'index.html').write_text('<html><body>Rehearsal site</body></html>\n')
    make_release(fixture / '1.2.3', '1.2.3')

    if mode == 'advance':
        advance_handoff(cloud, old, replacement, proof, ca, fixture, ('attached', 'routed-A'))
    else:
        step = advance_handoff(cloud, old, replacement, proof, ca, fixture, ('routed-AAAA', 'complete'))
        if step == 'routed-AAAA':
            advance_handoff(cloud, old, replacement, proof, ca, fixture, ('complete',))


def exercise(cloud, work, revision, *, api_handoff=False, retain=False):
    operator_key, operator = checkpoint_key(work) if retain else key(work, 'operator')
    client = runner_ipv4()
    builder_fw = make_firewall(cloud, 'builder', client, [22])
    runtime_fw = make_firewall(cloud, 'runtime', client, [22, 80, 443], offline=True)
    publisher_key, publisher = key(work, 'publisher')
    website_key, website_public = key(work, 'website')
    print('Build pinned serving stack and capture a snapshot.', flush=True)
    image = snapshot(cloud, work, revision, builder_fw, operator_key, operator)
    fixture, ca, tar = fixtures(work, run)

    def candidate(part):
        token = secrets.token_hex(32)
        server = make_server(cloud, part, image, runtime_fw, boot_data(operator, publisher, token))
        require(server.get('image', {}).get('id') == image, 'Server did not boot the exact snapshot.')
        host = Host(server, work, operator_key, 'situate-ops')
        host.enroll(token, work)
        host.ssh(f'sudo -n /usr/local/lib/situate/verify-boot.sh {revision}')
        host.ssh('sudo -n /usr/bin/python3 -I /usr/local/lib/situate/website_content.py install-key',
                 data=(' '.join(website_public.split()[:2]) + '\n').encode())
        return host

    def volume(part):
        return cloud.create('volumes', {'name': f'{cloud.scope}-{part}', 'size': 10,
                                        'location': LOCATION})['id']

    def attach(volume_id, host):
        cloud.action('volumes', volume_id, 'attach', {'server': host.id, 'automount': False})
        require(cloud.call('GET', f'volumes/{volume_id}')['volume']['server'] == host.id, 'Wrong volume attachment.')

    def fence(host):
        host.ssh(f'sudo -n systemctl stop {SERVICE} && {STATE} unmount && {STATE} fenced')
        check = host.probe(ca, APEX, '/healthz', allowed=(0, 7, 28))
        require(check.returncode != 0, 'Fenced host still serves the website.')

    print('Verify fresh SSH identity and offline boot before volume handoff.', flush=True)
    old = candidate('old')
    publication = volume('publication')
    attach(publication, old)
    prepare_volume(old, publication)
    transfer(old, tar)
    seed(old)
    first = receipt(old)
    activate(old, first, ca)
    acceptance(old, ca, fixture, '1.2.3', 'site')
    replacement = candidate('new')
    require(old.known.read_text().split()[2] != replacement.known.read_text().split()[2], 'SSH identity was cloned.')
    if api_handoff:
        old.ssh(f'{STATE} freeze')
        first = receipt(old, True)
        acceptance(old, ca, fixture, '1.2.3', 'site')
        proof = prepare_api_handoff(cloud, old, replacement, publication, image, first)
        proof_path = work / 'handoff.json'
        proof.save(proof_path)
        if retain:
            retain_handoff(cloud, old, replacement, proof, revision, ca)
        fence(old)

        remaining = ('detached',) if retain else ('detached', 'attached', 'routed-A', 'routed-AAAA', 'complete')
        for step in remaining:
            advance_handoff(cloud, old, replacement, Handoff.load(proof_path), ca, fixture, (step,))
        if retain:
            return image
        print('Direct API handoff resumed from live volume and both apex records.', flush=True)
    else:
        fence(old)
        cloud.action('volumes', publication, 'detach')
        attach(publication, replacement)
        replacement.ssh(f'{STATE} mount {publication}')
        print('Verify the replacement HTTPS listener and transferred publication.', flush=True)
        activate(replacement, first, ca)
        acceptance(replacement, ca, fixture, '1.2.3', 'site')
    replacement.ssh(f'{STATE} enable --confirm-publication')
    qualification = (f"curl -q -sS --noproxy '*' --max-time 10 --cacert /dev/stdin "
                     f"--connect-to {APEX}:443:127.0.0.1:24443")
    for path, status in (('/healthz', b'204'), ('/releases/current/update.json', b'404')):
        reply = replacement.ssh(f"{qualification} -o /dev/null -w '%{{http_code}}' https://{APEX}{path}",
                                data=ca.read_bytes(), key=publisher_key, login='deploy')
        require(reply.stdout == status, 'Private TLS route is unavailable or serves an unstaged candidate.')
    rejected = replacement.ssh('true', key=website_key, login='situate-website', allowed=(1,))
    require(b'Only website publication is permitted.' in rejected.stderr, 'The website key did not hit the forced command.')
    command = replacement.ssh_command('publish-website', website_key, 'situate-website')
    with subprocess.Popen(command, stdin=subprocess.PIPE, stdout=subprocess.PIPE, env=MIN_ENV) as child:
        try:
            send_line(child.stdin, {'index.html': 'dHJpYWw='})
            require('pending' in line(child.stdout, 4096), 'No pending website receipt.')
            require(replacement.probe(ca, APEX, '/').stdout == b'trial', 'Trial website was not served.')
            send_line(child.stdin, False)
            require(line(child.stdout, 4096) == {'complete': False}, 'Website rollback was not acknowledged.')
            require(child.wait(timeout=10) == 0, 'Website receiver did not close successfully.')
        finally:
            if child.poll() is None:
                child.kill()
    acceptance(replacement, ca, fixture, '1.2.3', 'site')
    transfer(replacement, tar)
    update(replacement)
    replacement.ssh(f'{STATE} freeze')
    second = receipt(replacement, mounted_read_only=True)
    fail = replacement.ssh('touch /opt/situate/rehearsal-forbidden', key=publisher_key, login='deploy', allowed=(0, 1))
    require(fail.returncode == 1 and b'Read-only file system' in fail.stderr, 'Frozen publication accepted a write or SSH was unavailable.')
    acceptance(replacement, ca, fixture, '1.2.4', 'site-next')
    print('Verify failback, rejection of stale state, and independent restore.', flush=True)
    replacement.ssh(f'sudo -n systemctl stop {SERVICE}')
    backup = replacement.ssh(f'sudo -n tar --numeric-owner -C {MOUNT} -cf - distribution website tls').stdout
    fence(replacement)
    cloud.action('volumes', publication, 'detach')
    attach(publication, old)
    old.ssh(f'{STATE} mount {publication}')
    try:
        bind_and_start(old, first)
    except RehearsalError:
        pass
    else:
        raise RehearsalError('Failback accepted stale publication.')
    activate(old, second, ca)
    acceptance(old, ca, fixture, '1.2.4', 'site-next')
    restored = volume('restore')
    attach(restored, replacement)
    prepare_volume(replacement, restored)
    try:
        bind_and_start(replacement, second)
    except RehearsalError:
        pass
    else:
        raise RehearsalError('Serving stack accepted an empty volume.')
    replacement.ssh(f'sudo -n tar --numeric-owner -C {MOUNT} -xf -', backup)
    activate(replacement, second, ca)
    acceptance(replacement, ca, fixture, '1.2.4', 'site-next')
    require(receipt(replacement, True) == second, 'Independent restore evidence differs.')
    reboot_restored_host(replacement, restored, ca)
    acceptance(replacement, ca, fixture, '1.2.4', 'site-next')
    replacement.ssh(f'{STATE} freeze && sudo -n test ! -e /etc/situate/serving-boot.json')
    require(receipt(replacement, True) == second, 'Reboot changed the restored publication.')
    print('Restored host reboot and boot permission revocation verified.', flush=True)
    fence(old)
    cloud.action('volumes', publication, 'detach')
    cloud.drop('servers', old.id)
    require(cloud.call('GET', f'servers/{old.id}', missing=True) is None, 'Hetzner did not confirm predecessor retirement.')
    return image


def qualify(cloud, revision, receipt_path=None, *, api_handoff=False):
    production = receipt_path is not None
    require(not (production and api_handoff), 'Direct API handoffs require the isolated rehearsal.')
    cloud.preflight(production=production)
    image = None
    try:
        with tempfile.TemporaryDirectory(prefix='situate-hosting-') as directory:
            image = exercise(cloud, Path(directory), revision, api_handoff=api_handoff)
    finally:
        interrupted = sys.exc_info()[0] is not None
        try:
            cloud.cleanup(production=production, keep_image=image if production else None)
        except (RehearsalError, OSError, ValueError, http.client.HTTPException) as error:
            detail = str(error) if isinstance(error, RehearsalError) else type(error).__name__
            message = f'Rehearsal cleanup not verified for rehearsal={cloud.scope}: {detail}'
            if not interrupted:
                raise RehearsalError(message) from None
            print(message, file=sys.stderr)
    if production:
        receipt = {'schemaVersion': 1, 'imageId': str(image), 'sourceRevision': revision,
                   'gates': dict.fromkeys(('offlineBoot', 'storageFence', 'httpsAndRedirects',
                                          'publicationAndFailback', 'independentRestore'), True)}
        with receipt_path.open('x') as output:
            json.dump(receipt, output)
    print('Snapshot boot, volume handoff, failback, restore and predecessor retirement verified.', flush=True)


def checkpoint_scope(ref, mode, origin, run_id, attempt, production):
    require(mode in {'full', 'start', 'advance', 'finish', 'cleanup'}, 'Unknown rehearsal handoff mode.')
    if mode == 'full':
        require(not origin, 'Full rehearsal cannot target a previous run.')
        return f'sit-prod-{run_id}-{attempt}' if production else f'sit-ci-{run_id}-{attempt}'
    require(not production and ref == 'refs/heads/immutable-infrastructure',
            'Checkpoints are restricted to the isolated API rehearsal branch.')
    if mode == 'start':
        require(not origin and attempt == '1', 'Start a new checkpoint rehearsal in a fresh workflow run.')
        return f'sit-ci-{run_id}-1'
    require(re.fullmatch(r'[1-9][0-9]{0,15}', origin) and origin != run_id,
            'Supply the originating run ID from the isolated checkpoint rehearsal.')
    return f'sit-ci-{origin}-1'


def execute_checkpoint(cloud, revision, mode):
    output = os.environ.get('GITHUB_OUTPUT')
    require(mode == 'finish' or output, 'Missing GitHub checkpoint step output.')
    with tempfile.TemporaryDirectory(prefix='situate-checkpoint-') as directory:
        work = Path(directory)
        if mode == 'start':
            cloud.preflight()
            exercise(cloud, work, revision, api_handoff=True, retain=True)
        else:
            resume_api_handoff(cloud, work, revision, mode)
    if mode != 'finish':
        with open(output, 'a', encoding='utf-8') as stream:
            stream.write('retained=true\n')
        raise CheckpointReached


def main():
    os.umask(0o077)
    args = sys.argv[1:]
    production = len(args) == 2 and args[0] == 'qualify-production'
    require(production or args in ([], ['cleanup']), 'Expected no arguments, cleanup, or qualify-production RECEIPT.')
    ref = os.environ.get('GITHUB_REF')
    event = os.environ.get('GITHUB_EVENT_NAME')
    if production:
        authorized = ref == 'refs/heads/main' and event in {'push', 'workflow_dispatch'}
    else:
        authorized = ref == 'refs/heads/immutable-infrastructure' and event in {'push', 'workflow_dispatch'}
    require(authorized and os.environ.get('GITHUB_REPOSITORY') == 'getsituate/situate',
            'Unexpected qualification repository or ref.')
    run_id = os.environ.get('GITHUB_RUN_ID', '')
    attempt = os.environ.get('GITHUB_RUN_ATTEMPT', '')
    require(re.fullmatch('[0-9]{1,16}', run_id) and re.fullmatch('[0-9]{1,3}', attempt), 'Invalid GitHub run identity.')
    mode = os.environ.get('REHEARSAL_HANDOFF') or 'full'
    require(mode == 'full' or event == 'workflow_dispatch', 'Checkpoint actions require a manual rehearsal dispatch.')
    scope = checkpoint_scope(ref, mode, os.environ.get('REHEARSAL_ORIGIN', ''), run_id, attempt, production)
    cloud = Cloud(os.environ.get('HCLOUD_TOKEN' if production else 'HCLOUD_REHEARSAL_TOKEN'), scope)
    if args == ['cleanup']:
        cloud.cleanup()
        return
    revision = os.environ.get('GITHUB_SHA', '')
    require(re.fullmatch('[a-f0-9]{40}', revision) and run(['git', 'rev-parse', 'HEAD']).stdout.decode().strip() == revision, 'Checkout does not match GitHub revision.')
    if mode != 'full':
        require(mode != 'cleanup', 'Use the explicit cleanup step.')
        execute_checkpoint(cloud, revision, mode)
    else:
        qualify(cloud, revision, Path(args[1]) if production else None,
                api_handoff=not production)


if __name__ == '__main__':
    try:
        main()
    except CheckpointReached:
        print('Rehearsal stopped at a verified checkpoint; resume from a separate workflow run.', flush=True)
        sys.exit(75)
    except (RehearsalError, OSError, ValueError, subprocess.TimeoutExpired) as error:
        detail = str(error) if isinstance(error, (RehearsalError, HandoffError)) else f'Rehearsal stopped: {type(error).__name__}.'
        print(detail, file=sys.stderr)
        sys.exit(1)
