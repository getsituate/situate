"""Compare both public address families with the private publication origin."""

from hashlib import sha256
from ipaddress import ip_address
import json
import socket
import subprocess
import sys


def get(url, *args):
    response = subprocess.check_output(
        ['curl', '-q', '--silent', '--show-error', '--noproxy', '*', '--max-time', '8',
         '--max-filesize', '16777216', '-w', '%{http_code}', *args, url], timeout=10)
    return int(response[-3:]), response[:-3]


def check(ipv4, ipv6, download_digest, update_digest, request=get, lookup=socket.getaddrinfo):
    apex, sync = 'getsituate.com', 'sync.getsituate.com'
    addresses = {ip_address(ipv4), ip_address(ipv6)}
    for host in (apex, sync):
        actual = {ip_address(entry[4][0]) for entry in lookup(host, 443, type=socket.SOCK_STREAM)}
        if actual != addresses:
            raise RuntimeError('Unexpected public DNS.')

    paths = ['/', '/healthz', '/releases/current/download.json', '/releases/current/update.json',
             '/releases/windows/current/download.json', '/releases/windows/current/update.json']
    origin = {path: request('http://127.0.0.1:18080' + path) for path in paths}
    if not all(status == 200 and body for status, body in origin.values()):
        raise RuntimeError('The publication origin is not ready.')
    for path, digest in zip(paths[2:4], (download_digest, update_digest)):
        if sha256(origin[path][1]).hexdigest() != digest:
            raise RuntimeError('Origin does not serve the verified publication.')
    for download, update in [(paths[2], paths[3]), (paths[4], paths[5])]:
        version = json.loads(origin[download][1])['version']
        if not version or version != json.loads(origin[update][1])['version']:
            raise RuntimeError('Inconsistent release metadata.')
    for address in [ipv4, f'[{ipv6}]']:
        for path, expected in origin.items():
            if request('https://' + apex + path, '--resolve', f'{apex}:443:{address}') != expected:
                raise RuntimeError('Public response differs from the publication origin.')
        for path, expected in [('/readyz', 404), ('/v1/sync/events', 401)]:
            if request('https://' + sync + path, '--resolve', f'{sync}:443:{address}')[0] != expected:
                raise RuntimeError('Unexpected sync admission.')


if __name__ == '__main__':
    check(*sys.argv[1:])
