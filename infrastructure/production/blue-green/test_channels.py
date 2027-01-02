from contextlib import nullcontext
import fcntl
import hashlib
import io
import json
import os
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import MagicMock, patch

from hosts import Hosts, Refused
import lease
import public_probe


class PublicationFence(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.site = self.root / 'site.lock'
        self.release = self.root / 'release.lock'
        self.release.touch()

    def locks(self):
        return lease.publication_locks(self.site, self.release, os.getuid())

    def test_conflicts_in_both_directions_and_releases_on_error(self):
        for path in (self.site, self.release):
            with path.open('a') as other:
                fcntl.flock(other, fcntl.LOCK_EX)
                with self.assertRaises(BlockingIOError), self.locks():
                    self.fail('Acquired a publisher lock twice')
            with self.locks(), path.open('a') as other, self.assertRaises(BlockingIOError):
                fcntl.flock(other, fcntl.LOCK_EX | fcntl.LOCK_NB)
        self.release.unlink()
        self.release.symlink_to(self.site)
        with self.assertRaises(OSError), self.locks():
            self.fail('Followed a symlink')

    def test_ssh_protocol_keeps_locks_across_reload_until_eof(self):
        origin = self.root / 'origin.py'
        origin.write_text("def reload_origin(source):\n    print(source.read_text(), file=open(__file__ + '.result', 'w'))\n")
        host = Hosts.__new__(Hosts)
        host.state = 1
        script = """import os,sys
sys.path.insert(0, sys.argv[1])
from lease import serve, publication_locks
serve(sys.argv[2], lambda: publication_locks(sys.argv[3], sys.argv[4], os.getuid()))"""
        command = [sys.executable, '-IB', '-c', script, Path(lease.__file__).parent, origin, self.site, self.release]
        with patch.object(host, 'ssh', return_value=nullcontext(command)), host.fence():
            host.assert_fenced()
            host.lease(json.dumps("first line\nsecond line"))
            self.assertEqual((self.root / 'origin.py.result').read_text(), 'first line\nsecond line\n')
            with self.assertRaises(BlockingIOError), self.locks():
                self.fail('Publication fence was released during reload')
        with self.locks():
            self.assertIsNone(host.lease)

    def test_resume_only_after_signals_and_require_successful_drain(self):
        host = Hosts.__new__(Hosts)
        host.slots = {1, 2}
        host.lease = lambda _: None
        for code, acknowledged in [(0, True), (1, True), (1, False)]:
            script = ("print('ok', flush=True);" if acknowledged else '') + f"raise SystemExit({code})"
            command = [sys.executable, '-IB', '-c', script]
            phases = []
            with patch.object(host, 'ssh', return_value=nullcontext(command)) as ssh:
                with self.assertRaises(Refused) if code else nullcontext():
                    host.drain(1, lambda phase, timeout: phases.append(phase))
                self.assertEqual(ssh.call_args.args[0], 1)
                self.assertEqual(phases, ['draining'] if acknowledged else [])

    def test_disconnect_is_not_permission_to_continue(self):
        host = Hosts.__new__(Hosts)
        host.state = 1
        command = [sys.executable, '-IB', '-c', "print('ok', flush=True)"]
        with patch.object(host, 'ssh', return_value=nullcontext(command)), self.assertRaisesRegex(RuntimeError, 'lost'):
            with host.fence():
                host.assert_fenced()


class Transfer(unittest.TestCase):
    def test_both_families_must_complete_the_verified_artifact(self):
        payload = b'q' * (2 * 1024 * 1024)
        feed = json.dumps(dict(size=len(payload), sha256=hashlib.sha256(payload).hexdigest(),
                               url='https://getsituate.com/releases/1.2.3/Situate.dmg')).encode()
        digest = hashlib.sha256(feed).hexdigest()
        addresses = []

        def connect(endpoint, timeout):
            addresses.append(endpoint)
            return MagicMock()

        def wrap(tcp, server_hostname):
            self.assertEqual(server_hostname, 'getsituate.com')
            data = second if len(addresses) == 2 else payload
            tls = MagicMock()
            headers = f'HTTP/1.1 200 OK\r\nContent-Length: {len(payload)}\r\n\r\n'.encode()
            tls.makefile.return_value = io.BytesIO(headers + data)
            return tls

        for second in (payload, payload[:-1], payload[:-1] + b'x'):
            addresses.clear()
            with self.subTest(valid=second == payload), patch.object(public_probe, 'get', return_value=(200, feed)), \
                 patch.object(public_probe.socket, 'create_connection', side_effect=connect), \
                 patch.object(public_probe.ssl, 'create_default_context') as context, \
                 patch.object(sys, 'stdin', io.StringIO('withdrawn\ndraining\n')), patch.object(sys, 'stdout', io.StringIO()) as out:
                context.return_value.wrap_socket.side_effect = wrap
                with nullcontext() if second == payload else self.assertRaisesRegex(RuntimeError, 'interrupted'):
                    public_probe.download_pair('192.0.2.7', '2001:db8::7', digest)
                self.assertEqual(addresses, [('192.0.2.7', 443), ('2001:db8::7', 443)])
                self.assertEqual(out.getvalue(), 'ok\nok\nok\n' if second == payload else 'ok\nok\n')

    def test_pinned_request_checks_the_response_length_and_sends_the_public_host(self):
        with patch.object(public_probe.socket, 'create_connection') as connect, \
             patch.object(public_probe.ssl, 'create_default_context') as context:
            tls = context.return_value.wrap_socket.return_value
            tls.makefile.return_value = io.BytesIO(b'HTTP/1.1 200 OK\r\nContent-Length: 3\r\n\r\nok\n')
            self.assertEqual(public_probe.get('/healthz', 'getsituate.com', '192.0.2.7'), (200, b'ok\n'))
            connect.assert_called_once_with(('192.0.2.7', 443), 8)
            self.assertIn(b'Host: getsituate.com\r\n', tls.sendall.call_args.args[0])
            tls.makefile.return_value = io.BytesIO(b'HTTP/1.1 200 OK\r\nContent-Length: 4\r\n\r\nok\n')
            with self.assertRaisesRegex(RuntimeError, 'length'):
                public_probe.get('/healthz', 'getsituate.com', '192.0.2.7')

    def test_only_numeric_addresses_can_select_a_probe_target(self):
        with patch.object(public_probe.socket, 'create_connection') as connect:
            for address in ('other.example', '--config', '192.0.2.7:8080', '192.0.2.7\n'):
                with self.assertRaises(ValueError):
                    public_probe.get('/', 'getsituate.com', address)
            connect.assert_not_called()
