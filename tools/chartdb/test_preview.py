"""Run with a local Docker engine: python3 tools/chartdb/test_preview.py"""

import json
import subprocess
import tempfile
import time
import unittest
from pathlib import Path

from preview import snapshot


class ChartDBTest(unittest.TestCase):
    def test_composite_foreign_key_snapshot(self):
        endpoint = subprocess.check_output(
            ['docker', 'context', 'inspect', '--format', '{{.Endpoints.docker.Host}}'],
            text=True,
        ).strip()
        self.assertTrue(endpoint.startswith('unix:///'))
        docker = ['docker', '--host', endpoint]
        postgres = subprocess.check_output([
            *docker, 'run', '--rm', '--detach', '--network=none',
            '-e', 'POSTGRES_USER=situate', '-e', 'POSTGRES_HOST_AUTH_METHOD=trust',
            'postgres:17-alpine@sha256:f9cf3e1f0066f0eb0c48707d864f0ac5941e9ff454a072077d97a4d278d07d73',
        ], text=True).strip()
        self.addCleanup(subprocess.run, [*docker, 'stop', postgres], check=True)
        execute = [*docker, 'exec', postgres]
        for _ in range(60):
            if subprocess.call([*execute, 'pg_isready', '-q', '-h', '127.0.0.1', '-U', 'situate']) == 0:
                break
            time.sleep(0.5)
        else:
            self.fail('PostgreSQL did not become ready')
        subprocess.run([*execute, 'psql', '-X', '-U', 'situate', '-c', '''
            CREATE TABLE devices(account_id int, id int, PRIMARY KEY(account_id, id));
            CREATE TABLE sessions(account_id int, device_id int, name text,
                FOREIGN KEY(account_id, device_id) REFERENCES devices(account_id, id));
            INSERT INTO devices VALUES(1, 2);
            INSERT INTO sessions VALUES(1, 2, 'private-synthetic-row');
        '''], check=True)
        with tempfile.TemporaryDirectory() as name:
            target = Path(name) / 'postgres'
            target.write_text(f'{endpoint}\n{postgres}\n')
            web = snapshot(target, Path(name) / 'build')
            data = (web / 'schema.json').read_text()
            self.assertNotIn('private-synthetic-row', data)
            self.assertCountEqual(
                [(key['column'], key['reference_column']) for key in json.loads(data)['fk_info']],
                [('account_id', 'account_id'), ('device_id', 'id')],
            )


if __name__ == '__main__':
    unittest.main()
