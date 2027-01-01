import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

import app


DIGEST = 'sha256:' + 'd' * 64
CONFIG = dict(STATE_IP='10.1.1.1', LB_IP='10.1.1.2', APP_IP='10.1.1.3',
              DB_PASSWORD='a' * 64, PROBE_KEY='b' * 64, CODE_KEY='c' * 64)


class Lifecycle(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        folder = Path(temp.name)
        self.ids = {name: str(i) * 64 for i, name in enumerate(app.SERVICES)}
        self.states = dict.fromkeys(app.SERVICES, 'running 0')
        self.events = []
        self.enterContext(patch.multiple(app, RUN=folder, DATA=folder, RECORD=folder / 'deployment.json'))
        self.enterContext(patch.object(app.os, 'umask'))
        self.enterContext(patch.object(app, 'print', create=True,
                                       side_effect=lambda *args, **kw: self.events.append(('ack', args, kw))))
        self.enterContext(patch.object(app, 'settings', return_value=CONFIG))
        self.enterContext(patch.object(app, 'run', side_effect=self.command))
        self.probe = self.enterContext(patch.object(app, 'probe'))

    def command(self, tool, action, *options, **kwargs):
        if tool == 'systemctl':
            self.assertEqual(options[-1], 'situate-tunnel@10.1.1.1.service')
        elif tool == 'curl':
            return 'ok'
        elif action == 'compose':
            self.assertEqual(kwargs['env']['BACKEND_DIGEST'], DIGEST)
            if 'up' in options:
                self.assertIn('never', options)
            else:
                return self.ids.get(options[-1], '')
        elif action == 'rm':
            self.assertEqual(set(options), set(self.ids.values()))
            self.events.append('rm')
        else:
            service = next(name for name, cid in self.ids.items() if options[-1] == cid)
            state = self.states[service]
            if action == 'inspect':
                suffix = ' ghcr.io/getsituate/situate-backend@' + DIGEST if service == 'backend' else ''
                return f'situate-app {service} {state}{suffix}'
            if action == 'kill' and options[0] == '--signal=USR1':
                self.assertEqual(service, 'backend')
                self.events.append(('streams', service))
                return
            self.events.append((action, service))
            if action == 'kill':
                self.assertEqual(options[0], '--signal=TERM')
                self.states[service] = 'exited 0'
            elif action == 'wait':
                self.assertEqual(state, 'exited 0')
                return '0'
            elif action == 'start':
                self.states[service] = 'running 0'
            else:
                self.fail(action)

    def invoke(self, *args):
        with patch.object(sys, 'argv', ['app.py', *args]):
            app.main()

    def drain(self):
        with patch.object(app.time, 'monotonic', side_effect=[0, 1, 180, 181]):
            self.invoke('drain')

    def test_slow_edge_timeout_keeps_upstreams_alive_and_prohibits_retirement(self):
        self.invoke('stage', DIGEST)
        with patch.object(app.time, 'monotonic', side_effect=[0, 901]), self.assertRaisesRegex(RuntimeError, 'edge'):
            self.invoke('drain')
        self.assertEqual(self.events, [('kill', 'edge'), ('streams', 'backend'), ('ack', ('ok',), {'flush': True})])
        self.assertFalse(json.loads(app.RECORD.read_bytes())['drained'])
        with self.assertRaises(RuntimeError):
            self.invoke('retire')

    def test_return_and_reuse(self):
        self.invoke('stage', DIGEST)
        self.invoke('probe')
        with self.assertRaises(RuntimeError):
            self.invoke('retire')
        self.drain()
        self.assertEqual(self.events, [('kill', 'edge'), ('streams', 'backend'), ('ack', ('ok',), {'flush': True}),
                                       ('wait', 'edge'),
                                       ('kill', 'gateway'), ('wait', 'gateway'), ('kill', 'backend'),
                                       ('wait', 'backend')])
        self.assertTrue(json.loads(app.RECORD.read_bytes())['drained'])
        self.invoke('restart')
        self.assertEqual(self.events[-3:], [('start', name) for name in app.SERVICES])
        self.assertEqual(self.probe.call_count, 3)
        self.drain()
        self.invoke('retire')
        self.assertEqual(self.events[-1], 'rm')
        self.assertFalse(app.RECORD.exists())
        self.states = dict.fromkeys(app.SERVICES, 'running 0')
        self.invoke('stage', DIGEST)

    def test_refuse_drift_and_uncertain_removal(self):
        self.invoke('stage', DIGEST)
        self.drain()
        for state in ('running 0', 'exited 137'):
            self.states['gateway'] = state
            with self.assertRaises(RuntimeError):
                self.invoke('retire')
        self.assertNotIn('rm', self.events)
        self.states['gateway'] = 'exited 0'

        def timeout(*args):
            if args[1] == 'rm':
                raise subprocess.TimeoutExpired('docker', 30)
            return self.command(*args)

        with patch.object(app, 'run', side_effect=timeout):
            with self.assertRaises(subprocess.TimeoutExpired):
                self.invoke('retire')
        self.assertTrue(app.RECORD.exists())

    def test_refuse_unpinned_or_duplicate_stage(self):
        for value in ('latest', DIGEST + ':tag', DIGEST.upper()):
            with self.assertRaises(RuntimeError):
                self.invoke('stage', value)
        self.invoke('stage', DIGEST)
        with self.assertRaises(RuntimeError):
            self.invoke('stage', DIGEST)


class Inputs(unittest.TestCase):
    def test_rfc1918_boundaries(self):
        for peer in ('10.0.0.0', '10.255.255.255', '172.16.0.0', '172.31.255.255',
                     '192.168.0.0', '192.168.255.255'):
            with self.subTest(peer=peer), patch.object(app, 'private_json', side_effect=[
                dict(CONFIG, LB_IP=peer), {'trusted_peer': '127.0.0.1'}
            ]):
                self.assertEqual(app.settings()['LB_IP'], peer)

    def test_only_exact_private_addresses(self):
        for peer in ('0.0.0.0', '127.0.0.1', '10.0.0.0/8', '10.1.1.1', '203.0.113.1', '10.1.1.2\n',
                     '9.255.255.255', '11.0.0.0', '172.15.255.255', '172.32.0.0', '192.167.255.255',
                     '192.169.0.0', '169.254.1.2', '100.64.0.1', '::1', '::ffff:10.1.1.2'):
            with self.subTest(peer=peer), patch.object(app, 'private_json', return_value=dict(CONFIG, LB_IP=peer)):
                with self.assertRaises((ValueError, RuntimeError)):
                    app.settings()

    def test_gateway_only_rewrites_one_private_upstream_in_the_expected_snippet(self):
        source = (app.HERE / '../../../backend/host/Caddyfile').read_text()
        self.assertIn('reverse_proxy 127.0.0.1:18081 {', app.gateway_config())
        proxy, = [line for line in source.splitlines() if 'reverse_proxy' in line]
        for changed in (source.replace('(upstream)', '(other)'), source.replace(':8080 ', ':8081 '),
                        source.replace(proxy, '\treverse_proxy 203.0.113.1:8080 {'), source + '\n' + proxy + '\n'):
            with patch.object(Path, 'read_text', return_value=changed), self.assertRaises(RuntimeError):
                app.gateway_config()

    def test_only_pinned_tunnel(self):
        unit = (app.HERE / 'situate-tunnel@.service').read_text()
        for setting in ('StrictHostKeyChecking=yes', 'GlobalKnownHostsFile=/dev/null', 'ExitOnForwardFailure=yes',
                        'IdentitiesOnly=yes', 'IdentityAgent=none', 'UserKnownHostsFile=${CREDENTIALS_DIRECTORY}/hosts',
                        'HostKeyAlias=situate-state', 'situate-state@%i'):
            self.assertIn(setting, unit)
        self.assertEqual(unit.count('-L '), 2)
        for port in (15432, 18080):
            self.assertIn(f'-L 127.0.0.1:{port}:127.0.0.1:{port}', unit)
