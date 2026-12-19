import json
import secrets
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

import launch


class DbGateTests(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.target = Path(directory.name) / 'situate-sync-fixture' / 'postgres'
        self.target.parent.mkdir(mode=0o700)
        self.endpoint = 'unix:///tmp/docker socket'
        self.postgres = secrets.token_hex(32)
        self.target.touch(mode=0o600)
        self.target.write_text(f'{self.endpoint}\n{self.postgres}\n')

    def test_rejects_untrusted_receipts_before_calling_docker(self):
        with patch.object(launch.subprocess, 'check_output') as docker:
            self.target.chmod(0o644)
            with self.target.open('rb') as receipt, self.assertRaises(ValueError):
                launch.launch(receipt)
            self.target.chmod(0o600)
            for contents in [f'tcp://example.test\n{self.postgres}', f'{self.endpoint}\n--help']:
                self.target.write_text(contents)
                with self.target.open('rb') as receipt, self.assertRaises(ValueError):
                    launch.launch(receipt)
            docker.assert_not_called()

    def test_only_the_viewer_receives_the_password_and_only_by_environment(self):
        password = secrets.token_hex(32)
        network = secrets.token_hex(32)
        labels = {launch.PROJECT: 'fixture', launch.RUN: secrets.token_hex(16),
                  'com.docker.compose.service': 'postgres'}
        inspection = '\n'.join(map(json.dumps, [
            labels, {'fixture_default': {'NetworkID': network}}, [f'POSTGRES_PASSWORD={password}'],
        ]))
        with patch.object(launch.subprocess, 'check_output', side_effect=[inspection, '0']) as output, \
                patch.object(launch.subprocess, 'run') as run, patch.object(launch, 'wait_for_browser'):
            with self.target.open('rb') as receipt:
                launch.launch(receipt)
        start, cleanup = run.call_args_list
        self.assertEqual(start.kwargs['env']['PASSWORD_local'], password)
        self.assertIn(network, start.args[0])
        self.assertIn('127.0.0.1::3000', start.args[0])
        for call in [start, cleanup, *output.call_args_list]:
            self.assertEqual(call.kwargs['env']['DOCKER_HOST'], self.endpoint)
            self.assertNotIn(password, ' '.join(call.args[0]))
            if call is not start:
                self.assertNotIn('PASSWORD_local', call.kwargs['env'])
