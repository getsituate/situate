import json
from pathlib import Path
import subprocess
import unittest
from unittest.mock import Mock, patch

import hosts
from rollout import Refused


def config():
    def node(i):
        return {'id': i, 'ip': f'192.0.2.{i}', 'key': 'ssh-ed25519 ' + str(i) * 68}

    return {'balancer': 5, 'ipv4': '192.0.2.9', 'ipv6': '2001:db8::9', 'network': 4,
            'state': node(3), 'apps': [node(1), node(2)], 'publication_volume': 10, 'backend_volume': 11,
            'pg_system_id': '23', 'database_oid': '42', 'namespace': 'a' * 64}


class HostPins(unittest.TestCase):
    def setUp(self):
        self.config = config()
        self.hosts = hosts.Hosts(hosts.target(json.dumps(self.config)), 'synthetic key')

    def test_reject_duplicate_server_keys_and_mounts(self):
        for field in ('id', 'ip', 'key'):
            data = config()
            data['apps'][0][field] = data['state'][field]
            with self.assertRaises(Refused):
                hosts.target(json.dumps(data))
        with self.assertRaises(Refused):
            hosts.target(json.dumps({**self.config, 'backend_volume': 10}))

    @patch('hosts.subprocess.run')
    def test_target_key_is_pinned_and_environment_is_not_forwarded(self, run):
        def check(args, **kw):
            identity = Path(args[args.index('-i') + 1])
            self.assertEqual(identity.stat().st_mode & 0o777, 0o600)
            self.assertEqual(set(kw['env']), {'PATH'})
            self.assertIn('StrictHostKeyChecking=yes', args)
            self.assertIn('situate-ops@192.0.2.1', args)
            entry, = [a.split('=', 1)[1] for a in args if a.startswith('UserKnownHostsFile=')]
            self.assertEqual(Path(entry).read_text().strip(), '192.0.2.1 ' + self.config['apps'][0]['key'])
            raise subprocess.TimeoutExpired(args, 1)
        run.side_effect = check
        with self.assertRaisesRegex(Refused, 'unconfirmed'):
            self.hosts.remote(1, 'probe')
        run.assert_called_once()

    def test_read_only_probe_rejects_another_namespace(self):
        self.hosts.remote = Mock(return_value=b'{"database_oid":"42","pg_system_id":"23","namespace":"other"}')
        with self.assertRaisesRegex(Refused, 'PostgreSQL identity'):
            self.hosts.database()

    def test_unreviewed_ingress_stops_staging_before_remote_changes(self):
        with patch.object(hosts.runtime, 'ingress_scope', return_value='unknown'), \
                patch.object(self.hosts, 'remote') as remote, self.assertRaisesRegex(Refused, 'ingress'):
            self.hosts.stage(2, {})
        remote.assert_not_called()

    def test_qualified_files_exist_and_the_marked_image_is_verified_before_staging(self):
        commands = []
        identity = b'sha256:' + b'a' * 64 + b' linux/amd64'
        def remote(server, *args, **kw):
            commands.append(args)
            if args[2:4] == ('docker', 'image'):
                return identity
            return b'False'
        def files(server, pairs):
            for source, _ in pairs:
                self.assertTrue(source.is_file(), source)
        self.hosts.lease = Mock()
        self.hosts.remote = remote
        self.hosts.files = files
        review = {'image_ref': hosts.pf.IMAGE + '@sha256:' + 'b' * 64,
                  'qualification': {'image_id': 'sha256:' + 'c' * 64}}
        with self.assertRaisesRegex(Refused, 'image ID'):
            self.hosts.stage(2, review)
        self.assertFalse(any('stage' in command for command in commands))
        review['qualification']['image_id'] = 'sha256:' + 'a' * 64
        self.hosts.stage(2, review)
        self.assertEqual(commands[-1][-2:], ('stage', 'sha256:' + 'b' * 64))
        identity = b'sha256:' + b'b' * 64 + b' linux/arm64'
        with self.assertRaisesRegex(Refused, 'platform'):
            self.hosts.stage(2, review)
        identity = b'sha256:' + b'b' * 64 + b' linux/amd64'
        self.hosts.stage(2, review)
        evidence = dict.fromkeys(('siteSha256', 'downloadSha256', 'updateSha256',
                                  'updaterSha256', 'signatureSha256'), 'd' * 64)
        self.hosts.remote = Mock(side_effect=[b'', b'10', json.dumps(evidence).encode(), b''])
        self.hosts.check_origin()
        self.hosts.public()
        self.assertEqual(self.hosts.remote.call_args.args[-2:], ('d' * 64, 'd' * 64))
