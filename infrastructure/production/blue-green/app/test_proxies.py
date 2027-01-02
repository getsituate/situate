"""Exercise the pinned proxies inside an isolated loopback network."""

from contextlib import ExitStack
import json
import os
from pathlib import Path
import subprocess
import tempfile
import time
import unittest
from unittest.mock import patch

import app


def run(*args, env=None):
    return subprocess.check_output(args, text=True, env=env, timeout=30, stderr=subprocess.PIPE).strip()


class Proxies(unittest.TestCase):
    def setUp(self):
        config = dict(PATH=os.environ['PATH'], BACKEND_DIGEST='sha256:' + 'a' * 64, DB_PASSWORD='b' * 64,
                      PROBE_KEY='c' * 64, CODE_KEY='d' * 64, APP_IP='127.0.0.2', LB_IP='127.0.0.3')
        services = json.loads(run('docker', 'compose', '--env-file', '/dev/null', '-f', app.HERE / 'compose.yaml',
                                  'config', '--format', 'json', env=config))['services']
        self.assertEqual(services['backend']['environment']['SITUATE_SYNC_OVERLAP'], 'v1')
        self.assertEqual(services['backend']['restart'], 'on-failure')
        self.assertTrue(services['backend']['image'].endswith('@' + config['BACKEND_DIGEST']))
        image = services['edge']['image']
        self.assertEqual(services['gateway']['image'], image)
        for service in services.values():
            self.assertEqual(service['network_mode'], 'host')
            self.assertEqual(service['pull_policy'], 'never')
            self.assertRegex(service['image'], r'@sha256:[a-f0-9]{64}$')
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        folder = Path(temp.name)
        names = ['getsituate.com', '*.getsituate.com']
        run('openssl', 'req', '-x509', '-newkey', 'ec', '-pkeyopt', 'ec_paramgen_curve:prime256v1', '-nodes',
            '-subj', '/CN=getsituate.com', '-addext', 'subjectAltName=' + ','.join('DNS:' + n for n in names),
            '-days', '1', '-keyout', folder / 'key.pem', '-out', folder / 'fullchain.pem')
        (folder / 'Caddyfile').write_text((app.HERE / 'Caddyfile').read_text())
        (folder / 'sync.caddy').write_text((app.HERE / '../../../backend/host/sync.caddy').read_text())
        (folder / 'Gateway').write_text(app.gateway_config())
        (folder / 'Origin').write_text('''{
    admin off
    auto_https off
}
http://:18080 {
    header X-Client {header.X-Forwarded-For}
    respond /healthz ok
    respond / home
    respond /releases/current/* `{ "version": "1.0" }`
    file_server {
        root /tmp
    }
}
http://:18081 {
    @anonymous {
        path /v1/sync/events
        not header X-Test-Source *
    }
    handle @anonymous {
        respond 401
    }
    handle /v1/sync/records {
        rewrite * /download
        file_server {
            root /tmp
        }
    }
    handle /healthz {
        respond ok
    }
    handle /readyz {
        respond ok
    }
    handle {
        respond "{header.X-Situate-Source}:{header.X-Situate-Admin}:{header.X-Situate-Probe}"
    }
}
''')
        self.container = run('docker', 'run', '--pull', 'never', '--network', 'none', '-d',
                             '-v', f'{folder}:/certs:ro', '-e', 'APP_IP=127.0.0.2', '-e', 'LB_IP=127.0.0.3',
                             '-e', 'PROBE_KEY=synthetic', image, 'sleep', '120')
        self.addCleanup(run, 'docker', 'rm', '-f', self.container)
        self.cmd('mkdir', '-p', '/run/sync', '/gate')
        self.cmd('touch', '/gate/public')
        for filename in ('Origin', 'Gateway', 'Caddyfile'):
            args = ['--adapter', 'caddyfile', '--config', '/certs/' + filename]
            self.cmd('caddy', 'validate', *args)
            self.cmd('caddy', 'start', '--pidfile', '/tmp/' + filename + '.pid', *args)

    def cmd(self, *args):
        return run('docker', 'exec', self.container, *args)

    def test_ingress(self):
        def request(host, path, *args, scheme='https', address='127.0.0.1'):
            port = 443 if scheme == 'https' else 80
            return self.cmd('curl', '-qsS', '--max-time', '5', '--cacert', '/certs/fullchain.pem',
                            '--resolve', f'{host}:{port}:{address}', *args, '-w', ' %{http_code}',
                            f'{scheme}://{host}{path}')

        def local(*args, stdin=None):
            if args[0] == 'systemctl':
                return
            ca = app.DATA / 'gateway/caddy/pki/authorities/local/root.crt'
            args = ['/data/caddy/pki/authorities/local/root.crt' if a == ca else a for a in args]
            return subprocess.check_output(['docker', 'exec', '-i', '-e', 'CURL_CA_BUNDLE=/certs/fullchain.pem',
                                            self.container, *args], input=stdin, text=True, timeout=10).strip()

        with patch.object(app, 'run', side_effect=local):
            app.probe(dict(STATE_IP='10.1.1.1', PROBE_KEY='synthetic'))
        for scheme in ('https', 'http'):
            self.assertEqual(request('getsituate.com', '/healthz', scheme=scheme), 'ok 200')
            self.assertEqual(request('sync.getsituate.com', '/readyz', scheme=scheme), '404')
        spoof = ['-H', 'X-Test-Source: yes', '-H', 'X-Situate-Admin: 1', '-H', 'X-Situate-Probe: synthetic',
                 '-H', 'X-Situate-Source: fake', '-H', 'X-Forwarded-For: fake']
        sync = ['sync.getsituate.com', '/v1/sync/events']
        self.assertEqual(request(*sync, *spoof), '127.0.0.1:: 200')
        self.assertEqual(request('admin.getsituate.com', '/', *spoof), '127.0.0.1:1: 200')
        self.assertEqual(request('admin.getsituate.com', '/v1/sync/events', *spoof), '404')
        proxy = ['--haproxy-clientip', '192.0.2.3']
        self.assertEqual(request(*sync, *spoof, *proxy, '--interface', '127.0.0.3', address='127.0.0.2'),
                         '192.0.2.3:: 200')
        with self.assertRaises(subprocess.CalledProcessError):
            request(*sync, *proxy, address='127.0.0.2')
        self.assertEqual(request('getsituate.com', '/healthz', '--interface', '127.0.0.3',
                                 scheme='http', address='127.0.0.2'), 'ok 200')
        # curl uses the destination family for the PROXY line, even with an IPv6 client.
        message = ('PROXY TCP6 2001:db8::1 2001:db8::2 12345 80\r\n'
                   'GET /healthz HTTP/1.1\r\nHost: getsituate.com\r\nConnection: close\r\n\r\n')
        with subprocess.Popen(['docker', 'exec', '-i', self.container, 'nc', '-w', '5', '-s', '127.0.0.3',
                               '127.0.0.2', '80'], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True) as tcp:
            tcp.stdin.write(message)
            tcp.stdin.flush()
            self.assertIn('X-Client: 2001:db8::1', tcp.stdout.read())
        ca = '/data/caddy/pki/authorities/local/root.crt'
        for header, status in [('', '403'), ('synthetic', '200')]:
            self.assertEqual(self.cmd('curl', '-qsS', '--cacert', ca, '-o', '/dev/null', '-w', '%{http_code}',
                                      '-H', 'X-Situate-Probe: ' + header, 'https://127.0.0.1:25443/readyz'), status)

    def test_download_and_sync_response_outlive_edge_listener(self):
        self.cmd('dd', 'if=/dev/zero', 'of=/tmp/download', 'bs=1M', 'count=8')
        with ExitStack() as stack:
            clients = []
            for host, path in [('getsituate.com', '/download'), ('sync.getsituate.com', '/v1/sync/records')]:
                args = ['docker', 'exec', self.container, 'curl', '-qfsS', '--limit-rate', '2M',
                        '--resolve', host + ':443:127.0.0.1', '--cacert', '/certs/fullchain.pem',
                        '--max-time', '20', 'https://' + host + path]
                client = stack.enter_context(subprocess.Popen(args, stdout=subprocess.PIPE))
                self.assertEqual(len(client.stdout.read(1024)), 1024)
                clients.append(client)
            self.cmd('kill', '-TERM', self.cmd('cat', '/tmp/Caddyfile.pid'))
            time.sleep(0.3)
            with self.assertRaises(subprocess.CalledProcessError):
                self.cmd('curl', '-qfsS', '--max-time', '2', 'http://127.0.0.1/')
            for client in clients:
                self.assertEqual(len(client.stdout.read()), 8 * 1024 * 1024 - 1024)
                self.assertEqual(client.wait(), 0)
