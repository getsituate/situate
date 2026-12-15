"""Serve a local ChartDB snapshot for one development backend run."""

import json
import re
import signal
import subprocess
import sys
import tempfile
from functools import partial
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path


class Preview(SimpleHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def end_headers(self):
        self.send_header('Cache-Control', 'no-store')
        self.send_header('X-Content-Type-Options', 'nosniff')
        self.send_header('Cross-Origin-Resource-Policy', 'same-origin')
        self.send_header('Content-Security-Policy',
                         "default-src 'self'; style-src 'self' 'unsafe-inline'; "
                         "img-src 'self' data: blob:; worker-src 'self' blob:; "
                         "frame-ancestors 'none'; form-action 'none'; object-src 'none'")
        super().end_headers()

    def send_head(self):
        if self.headers.get('Host') != f'127.0.0.1:{self.server.server_port}':
            return self.send_error(403)
        if self.path.startswith('/diagrams/'):
            self.path = '/index.html'
        return super().send_head()

    def list_directory(self, path):
        return self.send_error(404)


def schema_query(query):
    # ChartDB 1.21 joins both key arrays independently, producing spurious
    # cross-links for composite foreign keys. Match each pair by position.
    predicate = 'af.attnum = ANY(c.confkey)'
    if query.count(predicate) != 1:
        raise ValueError('Unexpected ChartDB foreign key query')
    return query.replace(predicate, 'af.attnum = c.confkey[array_position(c.conkey, a.attnum)]')


def snapshot(target, directory):
    endpoint, container = target.read_text().splitlines()
    if not endpoint.startswith('unix:///') or not re.fullmatch('[a-f0-9]{64}', container):
        raise ValueError('Invalid local PostgreSQL target')
    docker = ['docker', '--host', endpoint]
    print('Preparing ChartDB. The first build may take a few minutes.', flush=True)
    subprocess.run([*docker, 'build', '--output', f'type=local,dest={directory}',
                    str(Path(__file__).parent)], check=True)
    # Only the pinned query runs in the container. The browser has no database connection.
    result = subprocess.run([*docker, 'exec', '-i', '-e', 'PGOPTIONS=-c default_transaction_read_only=on',
                             container, 'psql', '-XAtq', '-U', 'situate', '-d', 'situate',
                             '-v', 'ON_ERROR_STOP=1'], input=schema_query((directory / 'schema.sql').read_text()).encode(),
                            stdout=subprocess.PIPE, check=True, timeout=30)
    if not json.loads(result.stdout).get('tables'):
        raise ValueError('No tables found in the local database')
    web = directory / 'web'
    (web / 'schema.json').write_bytes(result.stdout)
    return web


def main(target):
    with tempfile.TemporaryDirectory(prefix='situate-chartdb-') as name:
        web = snapshot(target, Path(name))
        handler = partial(Preview, directory=str(web))
        with ThreadingHTTPServer(('127.0.0.1', 0), handler) as server:
            server.timeout = 0.5
            print(f'ChartDB: http://127.0.0.1:{server.server_port}/', flush=True)
            while target.exists():
                server.handle_request()


if __name__ == '__main__':
    signal.signal(signal.SIGTERM, signal.default_int_handler)
    try:
        main(Path(sys.argv[1]))
    except KeyboardInterrupt:
        pass
    except (OSError, ValueError, subprocess.SubprocessError) as error:
        sys.exit(f'Could not open ChartDB: {error}')
