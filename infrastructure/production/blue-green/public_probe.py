"""Compare both public address families with the private publication origin."""

from contextlib import closing, ExitStack
from hashlib import sha256
from http.client import HTTPConnection, HTTPSConnection
from ipaddress import ip_address
import json
import re
import socket
import ssl
import sys


class PinnedHTTPS(HTTPSConnection):
    """Connect to the selected balancer IP, but authenticate the public hostname."""

    def __init__(self, host, address):
        self.address = str(ip_address(address))
        self.tls = ssl.create_default_context()
        super().__init__(host, timeout=8, context=self.tls)

    def connect(self):
        with socket.create_connection((self.address, self.port), self.timeout) as tcp:
            self.sock = self.tls.wrap_socket(tcp, server_hostname=self.host)


def get(path, host=None, address=None):
    connection = HTTPConnection('127.0.0.1', 18080, timeout=8) if host is None else PinnedHTTPS(host, address)
    limit = 16 * 1024 * 1024
    with closing(connection):
        connection.request('GET', path)
        with connection.getresponse() as response:
            length = response.length
            body = response.read(limit + 1)
            if len(body) > limit or (length is not None and len(body) != length):
                raise RuntimeError('Unexpected publication response length.')
            return response.status, body


def check(ipv4, ipv6, download_digest, update_digest, request=get, lookup=socket.getaddrinfo):
    apex, sync = 'getsituate.com', 'sync.getsituate.com'
    addresses = {ip_address(ipv4), ip_address(ipv6)}
    for host in (apex, sync):
        actual = {ip_address(entry[4][0]) for entry in lookup(host, 443, type=socket.SOCK_STREAM)}
        if actual != addresses:
            raise RuntimeError('Unexpected public DNS.')

    paths = ['/', '/healthz', '/releases/current/download.json', '/releases/current/update.json',
             '/releases/windows/current/download.json', '/releases/windows/current/update.json']
    origin = {path: request(path) for path in paths}
    if not all(status == 200 and body for status, body in origin.values()):
        raise RuntimeError('The publication origin is not ready.')
    for path, digest in zip(paths[2:4], (download_digest, update_digest)):
        if sha256(origin[path][1]).hexdigest() != digest:
            raise RuntimeError('Origin does not serve the verified publication.')
    for download, update in [(paths[2], paths[3]), (paths[4], paths[5])]:
        version = json.loads(origin[download][1])['version']
        if not version or version != json.loads(origin[update][1])['version']:
            raise RuntimeError('Inconsistent release metadata.')
    for address in (ipv4, ipv6):
        for path, expected in origin.items():
            if request(path, apex, address) != expected:
                raise RuntimeError('Public response differs from the publication origin.')
        for path, expected in [('/readyz', 404), ('/v1/sync/events', 401)]:
            if request(path, sync, address)[0] != expected:
                raise RuntimeError('Unexpected sync admission.')


def download_pair(ipv4, ipv6, digest):
    status, body = get('/releases/current/download.json')
    if status != 200 or sha256(body).hexdigest() != digest:
        raise RuntimeError('Unexpected release feed.')
    artifact = json.loads(body)
    url = re.fullmatch(r'https://getsituate\.com(/releases/[0-9][0-9a-zA-Z.+-]*/[A-Za-z0-9][A-Za-z0-9._+-]*\.dmg)',
                       artifact['url'])
    size = artifact['size']
    if not url or not isinstance(size, int) or size < 2:
        raise RuntimeError('Unexpected release URL or size.')
    with ExitStack() as stack:
        transfers = []
        for address in (ipv4, ipv6):
            connection = stack.enter_context(closing(PinnedHTTPS('getsituate.com', address)))
            connection.request('GET', url[1])
            response = stack.enter_context(connection.getresponse())
            first = response.read(1)
            if response.status != 200 or not first:
                raise RuntimeError('Expected an active download on the predecessor.')
            transfers.append((response, first))

        # Keep each response open until its cutover phase, without retrying a broken transfer.
        print('ok', flush=True)
        for phase, (response, first) in zip(('withdrawn', 'draining'), transfers):
            if sys.stdin.readline() != phase + '\n':
                raise RuntimeError('Download check cancelled.')
            checksum = sha256(first)
            received = len(first)
            while chunk := response.read(128 * 1024):
                received += len(chunk)
                if received > size:
                    raise RuntimeError('Download exceeds the published size.')
                checksum.update(chunk)
            if received != size or checksum.hexdigest() != artifact['sha256']:
                raise RuntimeError('Download interrupted or changed at cutover.')
            print('ok', flush=True)


if __name__ == '__main__':
    if sys.argv[1] == 'download':
        download_pair(*sys.argv[2:])
    else:
        check(*sys.argv[1:])
