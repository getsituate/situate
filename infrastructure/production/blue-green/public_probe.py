"""Compare both public address families with the private publication origin."""

from contextlib import ExitStack
from hashlib import sha256
from ipaddress import ip_address
import json
import re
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


def download_pair(ipv4, ipv6, digest):
    status, body = get('http://127.0.0.1:18080/releases/current/download.json')
    if status != 200 or sha256(body).hexdigest() != digest:
        raise RuntimeError('Unexpected release feed.')
    artifact = json.loads(body)
    url = artifact['url']
    if not re.fullmatch(r'https://getsituate\.com/releases/[0-9][0-9a-zA-Z.+-]*/[A-Za-z0-9][A-Za-z0-9._+-]*\.dmg', url):
        raise RuntimeError('Unexpected release URL.')
    with ExitStack() as stack:
        transfers = []
        for address in [ipv4, f'[{ipv6}]']:
            process = stack.enter_context(subprocess.Popen(
                ['curl', '-qfsS', '--noproxy', '*', '--resolve', f'getsituate.com:443:{address}',
                 '--connect-timeout', '8', '--max-time', '600', '--max-filesize', str(artifact['size']), url],
                stdin=subprocess.DEVNULL, stdout=subprocess.PIPE))
            stack.callback(process.kill)
            first = process.stdout.read(1)
            if not first or process.poll() is not None:
                raise RuntimeError('Expected an active download on the predecessor.')
            transfers.append((process, first))

        # Backpressure on the two pipes keeps these transfers on the predecessor.
        print('ok', flush=True)
        for phase, (process, first) in zip(('withdrawn', 'draining'), transfers):
            if sys.stdin.readline() != phase + '\n':
                raise RuntimeError('Download check cancelled.')
            checksum = sha256(first)
            size = len(first)
            while chunk := process.stdout.read(128 * 1024):
                checksum.update(chunk)
                size += len(chunk)
            if process.wait() or size != artifact['size'] or checksum.hexdigest() != artifact['sha256']:
                raise RuntimeError('Download interrupted or changed at cutover.')
            print('ok', flush=True)


if __name__ == '__main__':
    if sys.argv[1] == 'download':
        download_pair(*sys.argv[2:])
    else:
        check(*sys.argv[1:])
