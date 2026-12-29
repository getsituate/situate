#!/usr/bin/env python3
"""Qualify an immutable snapshot using temporary hosts and synthetic data."""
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

from rehearsal_fixture import fixtures, seed, update, receipt, transfer
from website_content import line, send_line


BASE_IMAGE = 161547269  # Ubuntu 24.04 amd64 in the Hetzner system-image catalog.
LOCATION = 'nbg1'
APEX = 'getsituate.com'
ROOT = Path(__file__).resolve().parents[3]
HERE = Path(__file__).resolve().parent
STATE = 'sudo -n /usr/local/lib/situate/state.sh'
SERVICE = 'situate-serving.service'
MOUNT = '/srv/situate-state'
MIN_ENV = {key: os.environ[key] for key in ('HOME', 'TMPDIR') if key in os.environ}
MIN_ENV['PATH'] = '/usr/bin:/bin:/usr/sbin:/sbin'


class RehearsalError(Exception):
    pass


class FirewallBusy(RehearsalError):
    """Hetzner explicitly rejected deletion before making a change."""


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
        require(bool(token and token.strip()), 'Configure the production Hetzner token.')
        self.token = token
        self.scope = scope
        self.unconfirmed_request = None
        self.pending_actions = []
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
            with error:
                if missing and error.code == 404:
                    return None
                try:
                    code = json.loads(error.read(8192)).get('error', {}).get('code', '')
                except (ValueError, AttributeError):
                    code = ''
            if not isinstance(code, str) or not re.fullmatch('[a-z_]{1,64}', code):
                code = 'provider_error'
            detail = f'Hetzner {method} {path.split("?")[0]}: HTTP {error.code} ({code}).'
            if method == 'DELETE' and path.startswith('firewalls/') and (
                    (error.code in (400, 409, 422, 423) and code == 'resource_in_use') or
                    (error.code, code) in ((409, 'conflict'), (423, 'locked'))):
                raise FirewallBusy(detail) from None
            raise RehearsalError(detail) from None
        except (OSError, http.client.HTTPException) as error:
            hint = 'No mutation was retried.' if method != 'GET' else 'Read did not settle.'
            raise RehearsalError(f'Hetzner {method} {path.split("?")[0]}: {type(error).__name__}. {hint}') from None
        require(len(body) <= 2_000_000, 'Unexpectedly large provider response.')
        return json.loads(body) if body else {}

    def list(self, kind):
        require(kind in self.collections, 'Unexpected resource collection.')
        query = '?per_page=50'
        if kind == 'images':
            query += '&type=snapshot'
        query += f'&label_selector=rehearsal%3D{self.scope}'
        result = self.call('GET', kind + query)
        require(not result.get('meta', {}).get('pagination', {}).get('next_page'), 'Refusing an unexpectedly large inventory.')
        return result[self.collections[kind]]

    def preflight(self):
        for kind in self.collections:
            require(not self.list(kind),
                    f'Qualification inventory is not empty ({kind}); nothing was provisioned.')
        kind = self.call('GET', 'server_types?name=cx23')['server_types']
        price = next((p for item in kind for p in item['prices'] if p['location'] == LOCATION), None)
        require(price and float(price['price_hourly']['gross']) <= 0.02, 'Test VM exceeds the permitted hourly rate.')

    def require_settled(self, error=None):
        if self.unconfirmed_request:
            reason = f'unconfirmed {self.unconfirmed_request}'
        elif self.pending_actions:
            reason = ', '.join(f'pending action {aid}' for aid in self.pending_actions)
        else:
            return
        detail = f' {error}' if isinstance(error, RehearsalError) else ''
        raise RehearsalError(f'Further changes blocked: {reason}.{detail}') from None

    def wait_action(self, action_id):
        for _ in range(120):
            response = self.call('GET', f'actions/{action_id}')
            data = response.get('action') if isinstance(response, dict) else None
            require(isinstance(data, dict) and type(data.get('id')) is int and data['id'] == action_id,
                    'Hetzner returned a different action.')
            status = data.get('status')
            require(status in ('running', 'success', 'error'), 'Unknown Hetzner action status.')
            if status != 'running':
                self.pending_actions.remove(action_id)
            if status == 'success':
                return
            if status == 'error':
                command = data.get('command')
                code = (data.get('error') or {}).get('code')
                if not isinstance(command, str) or not re.fullmatch('[a-z_]{1,64}', command):
                    command = 'unknown_action'
                if not isinstance(code, str) or not re.fullmatch('[a-z_]{1,64}', code):
                    code = 'provider_error'
                raise RehearsalError(f'Hetzner action {action_id} ({command}) failed: {code}.')
            time.sleep(2)
        raise RehearsalError(f'Hetzner action {action_id} did not settle; no mutation was retried.')

    def mutate(self, method, path, body=None, *, action_required=False):
        self.require_settled()
        # A lost response can still mean Hetzner accepted the request.
        self.unconfirmed_request = f'{method} {path}'
        try:
            result = self.call(method, path, body, missing=method == 'DELETE')
        except FirewallBusy:
            self.unconfirmed_request = None
            raise
        if result is None and method == 'DELETE':
            self.unconfirmed_request = None
            return
        require(isinstance(result, dict), 'Missing Hetzner response.')
        actions = result.get('next_actions', [])
        extra = result.get('actions', [])
        require(isinstance(actions, list) and isinstance(extra, list), 'Malformed Hetzner follow-up actions.')
        actions = actions + extra
        if action_required or result.get('action') is not None:
            actions = [result.get('action'), *actions]
        # Creation can also queue a start. Track both before waiting for either.
        action_ids = [a.get('id') if isinstance(a, dict) else None for a in actions]
        require(all(type(aid) is int and aid > 0 for aid in action_ids), 'Missing Hetzner action ID.')
        self.pending_actions = action_ids.copy()
        self.unconfirmed_request = None
        for action_id in action_ids:
            self.wait_action(action_id)
        return result

    def create(self, kind, body):
        body['labels'] = {'rehearsal': self.scope}
        result = self.mutate('POST', kind, body, action_required=kind == 'servers')
        return result[kind[:-1]]

    def action(self, kind, rid, action, payload=None):
        return self.mutate('POST', f'{kind}/{rid}/actions/{action}', payload or {}, action_required=True)

    def drop(self, kind, rid):
        self.mutate('DELETE', f'{kind}/{rid}')

    def drop_firewall(self, row):
        rid = row['id']
        require(type(rid) is int and rid > 0, 'Invalid qualification firewall ID.')
        # Hetzner can list deleted servers as attached for several minutes.
        attempts = 21
        for attempt in range(attempts):
            if attempt:
                time.sleep(15)
            result = self.call('GET', f'firewalls/{rid}', missing=True)
            if result is None:
                return
            firewall = result.get('firewall') if isinstance(result, dict) else None
            require(isinstance(firewall, dict) and type(firewall.get('id')) is int and firewall['id'] == rid and
                    firewall.get('name') == row['name'] and
                    firewall.get('labels') == {'rehearsal': self.scope} and
                    isinstance(firewall.get('applied_to'), list),
                    f'Cannot verify qualification firewall {rid}.')
            if firewall['applied_to']:
                continue
            try:
                self.drop('firewalls', rid)
            except FirewallBusy:
                if attempt + 1 == attempts:
                    raise
                continue
            break
        else:
            raise RehearsalError(f'Qualification firewall {rid} is still attached.')

        # Only repeat reads after an accepted deletion, never the delete itself.
        def absent():
            require(not any(item['id'] == rid for item in self.list('firewalls')),
                    'Deleted firewall still listed.')
        retry(absent, f'firewall {rid} to disappear from inventory', attempts=10, interval=2)

    def cleanup(self, *, keep_image=None):
        self.require_settled()
        valid = {'servers': {'builder', 'old', 'new'}, 'volumes': {'publication', 'restore'},
                 'firewalls': {'builder', 'runtime'}, 'images': {'image'}, 'primary_ips': set()}
        problems = []
        keep_ids = {'images': {keep_image}} if keep_image is not None else {}
        for kind in ('servers', 'volumes', 'images', 'firewalls', 'primary_ips'):
            for row in self.list(kind):
                label = row.get('name') or (row.get('description') if kind == 'images' else None)
                if row.get('labels', {}).get('rehearsal') != self.scope or label not in {f'{self.scope}-{part}' for part in valid[kind]}:
                    problems.append(kind)
                    continue
                if row['id'] in keep_ids.get(kind, ()):
                    continue
                try:
                    if kind == 'firewalls':
                        self.drop_firewall(row)
                    else:
                        self.drop(kind, row['id'])
                except (OSError, RehearsalError) as error:
                    self.require_settled(error)
                    raise
        leftovers = [kind for kind in self.collections
                     if any(row['id'] not in keep_ids.get(kind, ())
                            for row in self.list(kind))]
        remaining = ', '.join(sorted(set(problems + leftovers)))
        require(not remaining, f'Qualification cleanup is incomplete: {remaining}.')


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


def check_backend_routes(host, ca):
    checks = [('sync', '/readyz', b'404'), ('sync', '/v1/sync/events', b'503'), ('sync', '/', b'404')]
    # The intermediate receiver release and the reverse handoff keep the sync-only Caddyfile.
    if f'https://admin.{APEX}' in (ROOT / 'infrastructure/backend/host/sync.caddy').read_text():
        checks.extend([('admin', '/', b'503'), ('admin', '/readyz', b'404'), ('admin', '/v1/sync/events', b'404')])
    for subdomain, path, status in checks:
        response = host.probe(ca, f'{subdomain}.{APEX}', path, ('--no-fail', '-o', '/dev/null', '-w', '%{http_code}'))
        require(response.stdout == status, f'Unexpected {subdomain} route before backend activation: {path}.')


def acceptance(host, ca, fixture, version, site):
    require(host.probe(ca, APEX, '/').stdout == (fixture / site / 'index.html').read_bytes(), 'Website bytes differ.')
    check_backend_routes(host, ca)
    for alias in (f'www.{APEX}', f'reboot.{APEX}'):
        redirect = host.probe(ca, alias, '/probe?test=1', ('-o', '/dev/null', '-w', '%{http_code} %{redirect_url}')).stdout.decode()
        require(redirect == f'301 https://{APEX}/probe?test=1', 'Wrong HTTPS redirect.')
    for path in ('download.json', 'update.json'):
        require(host.probe(ca, APEX, f'/releases/current/{path}').stdout == (fixture / version / 'metadata' / path).read_bytes(), 'Release metadata differs.')
    for artifact in ('one.dmg', 'one.tar.gz', 'one.tar.gz.sig'):
        require(host.probe(ca, APEX, f'/releases/{version}/{artifact}').stdout == (fixture / version / artifact).read_bytes(), 'Release bytes differ.')



def runner_ipv4():
    public_ip = run(['curl', '-q', '-4fsS', '--max-time', '10', 'https://api.ipify.org']).stdout.decode().strip()
    client = ipaddress.IPv4Address(public_ip)
    require(client.is_global, 'Expected a public runner IPv4 address.')
    return f'{client}/32'


def exercise(cloud, work, revision):
    operator_key, operator = key(work, 'operator')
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


def qualify(cloud, revision, receipt_path):
    cloud.preflight()
    image = None
    try:
        with tempfile.TemporaryDirectory(prefix='situate-hosting-') as directory:
            image = exercise(cloud, Path(directory), revision)
    finally:
        interrupted = sys.exc_info()[0] is not None
        try:
            cloud.cleanup(keep_image=image)
        except (RehearsalError, OSError, ValueError, http.client.HTTPException) as error:
            detail = str(error) if isinstance(error, RehearsalError) else type(error).__name__
            message = f'Rehearsal cleanup not verified for rehearsal={cloud.scope}: {detail}'
            if not interrupted:
                raise RehearsalError(message) from None
            print(message, file=sys.stderr)
    receipt = {'schemaVersion': 1, 'imageId': str(image), 'sourceRevision': revision,
               'gates': dict.fromkeys(('offlineBoot', 'storageFence', 'httpsAndRedirects',
                                      'publicationAndFailback', 'independentRestore'), True)}
    with receipt_path.open('x') as output:
        json.dump(receipt, output)
    print('Snapshot boot, volume handoff, failback, restore and predecessor retirement verified.', flush=True)


def main():
    os.umask(0o077)
    args = sys.argv[1:]
    require(len(args) == 2 and args[0] == 'qualify-production', 'Expected qualify-production RECEIPT.')
    ref = os.environ.get('GITHUB_REF')
    event = os.environ.get('GITHUB_EVENT_NAME')
    authorized = ref == 'refs/heads/main' and event in {'push', 'workflow_dispatch'}
    require(authorized and os.environ.get('GITHUB_REPOSITORY') == 'getsituate/situate',
            'Unexpected qualification repository or ref.')
    run_id = os.environ.get('GITHUB_RUN_ID', '')
    attempt = os.environ.get('GITHUB_RUN_ATTEMPT', '')
    require(re.fullmatch('[0-9]{1,16}', run_id) and re.fullmatch('[0-9]{1,3}', attempt), 'Invalid GitHub run identity.')
    revision = os.environ.get('GITHUB_SHA', '')
    require(re.fullmatch('[a-f0-9]{40}', revision) and run(['git', 'rev-parse', 'HEAD']).stdout.decode().strip() == revision, 'Checkout does not match GitHub revision.')
    cloud = Cloud(os.environ.get('HCLOUD_TOKEN'), f'sit-prod-{run_id}-{attempt}')
    qualify(cloud, revision, Path(args[1]))


if __name__ == '__main__':
    try:
        main()
    except (RehearsalError, OSError, ValueError, subprocess.TimeoutExpired) as error:
        detail = str(error) if isinstance(error, RehearsalError) else f'Rehearsal stopped: {type(error).__name__}.'
        print(detail, file=sys.stderr)
        sys.exit(1)
