import http.client
import json
import os
import runpy
from pathlib import Path
import ssl
import subprocess
import tempfile
import unittest
from unittest.mock import patch
import uuid

import origin


HERE = Path(__file__).resolve().parent
PRODUCTION = HERE.parents[1]
RULES = PRODUCTION / 'docker/nginx.conf'
PRIVATE = PRODUCTION / 'immutable/qualification-nginx.conf'


class OriginTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        folder = self.root / 'origin'
        folder.mkdir()
        for name, value in {'ORIGIN': folder, 'ACTIVE': folder / 'active.conf',
                            'PENDING': folder / 'pending'}.items():
            mock = patch.object(origin, name, value)
            mock.start()
            self.addCleanup(mock.stop)

    def use_fixture_owner(self):
        # Unprivileged runners cannot assign host root or the production GID.
        if os.geteuid() != 0:
            self.enterContext(patch.object(origin, 'CONFIG_OWNER', (os.geteuid(), os.getegid())))

    def assert_config_access(self):
        for path in (origin.ACTIVE, origin.active_config()):
            info = path.stat()
            self.assertEqual((info.st_uid, info.st_gid), origin.CONFIG_OWNER)
            self.assertEqual(info.st_mode & 0o7777, 0o640)

    def test_ownership_failure_keeps_the_candidate_private_and_inactive(self):
        with patch.object(origin.os, 'fchown', side_effect=PermissionError) as assign, \
                self.assertRaises(PermissionError):
            origin.install('prepare', RULES, PRIVATE)
        self.assertEqual(assign.call_args.args[1:], (0, 101))
        self.assertFalse(origin.ACTIVE.exists())
        candidate, = origin.ORIGIN.glob('*.conf')
        self.assertEqual(candidate.stat().st_mode & 0o7777, 0o600)

    def test_refuse_drift_and_interrupted_reload(self):
        changed = self.root / 'changed'
        changed.write_text(RULES.read_text().replace('http {', 'http  {'))
        with self.assertRaises(ValueError):
            origin.install('prepare', changed, PRIVATE)
        origin.PENDING.touch()
        with self.assertRaisesRegex(RuntimeError, 'pending'):
            origin.install('reload', RULES, PRIVATE)

    def test_refuse_unexpected_image(self):
        with patch.object(origin, 'run', side_effect=['container', 'nginx@sha256:a', 'nginx@sha256:b']), \
                self.assertRaisesRegex(RuntimeError, 'digest'):
            origin.serving_container()

    def test_failed_rollback_blocks_next_attempt(self):
        self.use_fixture_owner()
        with patch.object(origin, 'run'), patch.object(origin, 'serving_container'), \
                patch.object(origin, 'reload_and_check', side_effect=RuntimeError('not healthy')):
            origin.install('prepare', RULES, PRIVATE)
            old = origin.active_config()
            with self.assertRaisesRegex(RuntimeError, 'not healthy'):
                origin.install('reload', RULES, PRIVATE)
            self.assertEqual(origin.active_config(), old)
            self.assert_config_access()
            self.assertTrue(origin.PENDING.exists())

    def test_compose_contract(self):
        def config(path):
            return json.loads(origin.run('docker', 'compose', '--env-file', '/dev/null',
                                         '-f', str(path), 'config', '--format', 'json'))

        site = config(HERE / 'compose.yaml')
        db = config(HERE / 'postgres.yaml')
        self.assertEqual(site['name'], 'situate-immutable')
        self.assertEqual(db['name'], 'situate-backend')
        services = site['services'] | db['services']
        expected = {'website': ('18080', 8080), 'qualification': ('24443', 8443), 'postgres': ('15432', 5432)}
        self.assertEqual(set(services), set(expected))
        for name, service in services.items():
            self.assertEqual([(p['host_ip'], p['published'], p['target']) for p in service['ports']],
                             [('127.0.0.1', *expected[name])])
            self.assertEqual(service['pull_policy'], 'never')
            for mount in service['volumes']:
                self.assertFalse(mount.get('bind', {}).get('create_host_path', False))
                self.assertEqual(mount.get('read_only', False), name != 'postgres')
        self.assertFalse(services['postgres']['networks'].keys() & services['website']['networks'].keys())
        self.assertEqual(services['postgres']['entrypoint'][0], 'postgres')
        self.assertTrue(services['website']['read_only'])
        self.assertEqual(services['website']['user'], f'101:{origin.CONFIG_OWNER[1]}')
        self.assertRegex(services['website']['image'], r'^nginx@sha256:[a-f0-9]{64}$')
        self.assertRegex(services['qualification']['image'], r'^caddy@sha256:[a-f0-9]{64}$')
        self.assertIn(services['qualification']['image'], (HERE.parent / 'app/compose.yaml').read_text())
        self.assertIn(services['postgres']['image'], (PRODUCTION.parent / 'backend/host/compose.yaml').read_text())

    def isolated_stack(self, filename, replacements):
        text = (HERE / filename).read_text()
        for key, value in replacements.items():
            self.assertIn(key, text)
            text = text.replace(key, str(value))
        path = self.root / filename
        path.write_text(text)
        command = ('docker', 'compose', '--env-file', '/dev/null', '-p', 'test-' + uuid.uuid4().hex, '-f', str(path))
        self.addCleanup(origin.run, *command, 'down', '-v')
        return command

    def test_empty_database_stays_empty(self):
        data = self.root / 'empty'
        data.mkdir()
        stack = self.isolated_stack('postgres.yaml', {'/srv/situate-backend/postgres': data, '15432:': ':'})
        with self.assertRaises(subprocess.CalledProcessError):
            origin.run(*stack, 'run', '--rm', '-T', 'postgres')
        self.assertEqual(list(data.iterdir()), [])

    def test_backup_discovers_existing_cluster(self):
        stack = self.isolated_stack('postgres.yaml', {
            'type: bind': 'type: volume', '/srv/situate-backend/postgres': 'fixture',
            '        bind: { create_host_path: false }': '', '15432:': ':',
            'networks:\n  database:': 'volumes:\n  fixture:\n\nnetworks:\n  database:'})
        # Seed only the disposable project volume, before starting the actual service.
        origin.run(*stack, 'run', '--rm', '-T', '--entrypoint', 'initdb', 'postgres',
                   '-U', 'situate', '--auth-local=trust', '--auth-host=reject')
        origin.run(*stack, 'up', '--wait', '--wait-timeout', '15')
        sql = (*stack, 'exec', '-T', 'postgres', 'psql', '-Xw', '-U', 'situate', '-c')
        origin.run(*sql, 'CREATE DATABASE situate', 'postgres')
        origin.run(*sql, "CREATE TABLE service_state (id int, namespace bytea); "
                   "INSERT INTO service_state VALUES (1, decode(repeat('ab', 32), 'hex'))", 'situate')
        backup = runpy.run_path(str(PRODUCTION.parent / 'backend/backup.py'))
        with patch.dict(os.environ, BACKUP_COMPOSE_PROJECT=stack[stack.index('-p') + 1],
                        BACKUP_NAMESPACE='ab' * 32):
            self.assertTrue(subprocess.check_output(backup['postgres']()).startswith(b'PGDMP'))

    def test_docker_reload_and_live_publication(self):
        certs = self.root / 'certs'
        certs.mkdir()
        subprocess.run(['openssl', 'req', '-x509', '-newkey', 'rsa:2048', '-nodes', '-days', '1',
                        '-subj', '/CN=getsituate.com', '-addext', 'subjectAltName=DNS:getsituate.com',
                        '-keyout', certs / 'key.pem', '-out', certs / 'fullchain.pem'],
                       check=True, stderr=subprocess.PIPE)
        site = self.root / 'website'
        dist = self.root / 'distribution'
        for name in ['first', 'second']:
            for folder, filename in [(site, 'index.html'), (dist, 'update.json')]:
                (folder / name).mkdir(parents=True)
                (folder / name / filename).write_text(name)
            (dist / name / 'download.json').write_text('download-' + name)
        (site / 'current').symlink_to('first')
        (dist / 'current-release').symlink_to('first')
        candidate = dist / '.qualification-view/releases/current'
        candidate.mkdir(parents=True)
        (candidate / 'update.json').write_text('private')
        self.use_fixture_owner()
        stack = self.isolated_stack('compose.yaml', {
            'user: "101:101"': f'user: "101:{origin.CONFIG_OWNER[1]}"',
            '/srv/situate-state/website': site, '/opt/situate': dist, '/srv/situate-state/tls/qualification': certs,
            './Caddyfile': HERE / 'Caddyfile', '18080:': ':', '24443:': ':'})
        # The runner owns OpenSSL's 0600 key. Caddy runs as root without
        # DAC_OVERRIDE, so the bind mount must match production ownership.
        image = origin.run(*stack, 'config', '--images', 'website')
        origin.run('docker', 'run', '--rm', '--pull=never', '--network=none',
                   '--cap-drop=ALL', '--cap-add=CHOWN', '-v', f'{certs}:/certs',
                   '--entrypoint', 'chown', image, '0:0', '/certs/key.pem')
        with patch.object(origin, 'COMPOSE', stack):
            origin.install('prepare', RULES, PRIVATE)
            self.assert_config_access()
            origin.run(*stack, 'up', '--wait', '--wait-timeout', '20')
            cid = origin.serving_container()
            public = int(origin.run(*stack, 'port', 'website', '8080').split(':')[-1])
            private = int(origin.run(*stack, 'port', 'qualification', '8443').split(':')[-1])

            def get(path, tls=False):
                conn = http.client.HTTPConnection('127.0.0.1', public, timeout=3)
                if tls:
                    context = ssl.create_default_context(cafile=str(certs / 'fullchain.pem'))
                    conn = http.client.HTTPConnection('127.0.0.1', private, timeout=3)
                    conn.connect()
                    conn.sock = context.wrap_socket(conn.sock, server_hostname='getsituate.com')
                try:
                    conn.request('GET', path, headers={'Host': 'getsituate.com'})
                    response = conn.getresponse()
                    return response.status, response.read()
                finally:
                    conn.close()

            feed = '/releases/current/update.json'
            self.assertEqual(get('/'), (200, b'first'))
            self.assertEqual(get(feed), (200, b'first'))
            self.assertEqual(get(feed, True), (200, b'private'))
            old = origin.active_config()
            change = self.root / 'change.conf'
            change.write_text(RULES.read_text().replace('Disallow:', 'Disallow: /test'))
            package = dist / 'releases/1.2.3/test.dmg'
            package.parent.mkdir(parents=True)
            payload = b'fixture-' * (2 ** 21)
            package.write_bytes(payload)
            download = http.client.HTTPConnection('127.0.0.1', public, timeout=10)
            self.addCleanup(download.close)
            download.request('GET', '/releases/1.2.3/test.dmg')
            response = download.getresponse()
            self.assertEqual(response.status, 200)
            start = response.read(1024)
            origin.install('reload', change, PRIVATE)
            self.assert_config_access()
            self.assertEqual(start + response.read(), payload)
            self.assertIn(b'Disallow: /test', get('/robots.txt')[1])
            self.assertTrue(old.exists())
            active = origin.active_config()
            # Switch directory links from the Linux side of Docker Desktop's file share.
            origin.run('docker', 'run', '--rm', '--pull=never', '--network=none',
                       '-v', f'{site}:/site', '-v', f'{dist}:/dist', '--entrypoint', 'sh', image, '-ec',
                       'ln -s second /site/next; mv -Tf /site/next /site/current; '
                       'ln -s second /dist/next; mv -Tf /dist/next /dist/current-release')
            self.assertEqual(origin.run('docker', 'exec', cid, 'readlink', '/srv/website/current'), 'second')
            self.assertEqual(get('/'), (200, b'second'))
            self.assertEqual(get(feed), (200, b'second'))
            change.write_text(RULES.read_text() + 'invalid;')
            with self.assertRaises(subprocess.CalledProcessError):
                origin.install('reload', change, PRIVATE)
            self.assertEqual(origin.active_config(), active)
            change.write_text(RULES.read_text().replace('return 200', 'return 503'))
            with self.assertRaisesRegex(RuntimeError, 'expected generation'):
                origin.install('reload', change, PRIVATE)
            self.assertFalse(origin.PENDING.exists())
            self.assertEqual(origin.active_config(), active)
            self.assertEqual(origin.serving_container(), cid)
            self.assertEqual(get('/'), (200, b'second'))
            self.assertEqual(get(feed), (200, b'second'))
            self.assertEqual(get('/healthz', True)[0], 204)
            (candidate / 'update.json').unlink()
            self.assertEqual(get(feed, True)[0], 404)
