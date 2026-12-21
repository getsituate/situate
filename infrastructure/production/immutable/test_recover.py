import json
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parents[1] / 'backend'))
import recover
from recover import BACKEND, SERVICE, STATE, Refusal


class BootRecovery(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.run = self.root / 'run'
        self.binding = self.root / 'boot.json'
        self.volume = self.root / 'backend-volume'
        self.volume.write_text('33')
        self.ids = ['11', '22', '33']
        self.calls = []
        self.failure = None
        self.patch(recover, 'RUN', self.run)
        self.patch(recover, 'BINDING', self.binding)
        self.patch(recover.rollout, 'VOLUME', self.volume)
        self.patch(recover.rt, 'GATE', self.root / 'gate')
        self.patch(recover.rt, 'volume_device')
        self.patch(recover.rt, 'site')
        self.patch(recover.rt, 'run', self.command)
        self.patch(recover.rollout, 'close')
        self.write_binding()

    def patch(self, obj, name, *args, **kwargs):
        change = patch.object(obj, name, *args, **kwargs)
        self.addCleanup(change.stop)
        return change.start()

    def write_binding(self):
        recover.rt.write(self.binding, json.dumps(self.ids).encode())

    def command(self, *args, **kwargs):
        self.calls.append(args)
        if args == self.failure:
            raise Refusal('interrupted')
        if args[-1] == '--instance-id':
            return '11'
        if args[:2] == (STATE, 'mount'):
            self.assertFalse(self.binding.exists())
            self.run.mkdir()
            (self.run / 'volume').write_text(args[2] + '\n')
        if args[-1] == HERE / 'verify-state.py':
            return ' '.join(['a' * 64] * 3)
        return ''

    def boot(self):
        recover.recover()

    def test_consumes_permission_then_checks_backend_before_enabling_writes(self):
        self.boot()
        self.assertEqual(json.loads(self.binding.read_bytes()), self.ids)
        steps = [(STATE, 'mount', '22'), (STATE, 'bind', *['a' * 64] * 3),
                 ('systemctl', 'start', SERVICE), (BACKEND, 'boot', '33'), (BACKEND, 'check', '33'),
                 (STATE, 'enable', '--confirm-publication'), (STATE, 'writable')]
        self.assertEqual([a for a in self.calls if a in steps][:len(steps)], steps)
        with self.assertRaises(Refusal):
            self.boot()

    def test_https_failure_keeps_backend_and_writes_closed(self):
        recover.rt.site.side_effect = Refusal('unavailable')
        with patch.object(recover.time, 'sleep'), self.assertRaises(Refusal):
            self.boot()
        self.assertNotIn((BACKEND, 'boot', '33'), self.calls)
        self.assertNotIn((STATE, 'enable', '--confirm-publication'), self.calls)
        self.assertFalse(self.binding.exists())

    def test_publication_only_has_no_backend_commands(self):
        self.ids.pop()
        self.volume.unlink()
        self.write_binding()
        self.boot()
        self.assertFalse(any(args[0] == BACKEND for args in self.calls))

    def test_refuses_foreign_instance_missing_backend_and_aliased_volumes_before_mount(self):
        for ids in (['12', '22', '33'], ['11', '22'], ['11', '22', '44'],
                    ['11', '33', '33'], ['11', '..', '33']):
            self.ids = ids
            self.write_binding()
            with self.assertRaises(Refusal):
                self.boot()
        self.assertFalse(any(args[0] == STATE for args in self.calls))

    def test_interrupted_publication_cannot_start_serving_or_replay(self):
        self.failure = ('/usr/bin/python3', HERE / 'verify-state.py')
        with self.assertRaises(Refusal):
            self.boot()
        self.assertNotIn(('systemctl', 'start', SERVICE), self.calls)
        self.assertFalse(self.binding.exists())

    def test_failed_backend_verification_closes_access_and_leaves_writes_frozen(self):
        self.failure = (BACKEND, 'check', '33')
        with self.assertRaises(Refusal):
            self.boot()
        recover.rollout.close.assert_called_once()
        self.assertIn(('systemctl', 'stop', SERVICE), self.calls)
        self.assertNotIn((STATE, 'enable', '--confirm-publication'), self.calls)
        self.assertFalse(self.binding.exists())

    def test_cannot_arm_a_frozen_or_wrong_volume(self):
        self.binding.unlink()
        self.run.mkdir()
        (self.run / 'volume').write_text('23')
        with self.assertRaises(Refusal):
            recover.arm(self.ids)
        (self.run / 'volume').write_text('22')
        self.failure = (STATE, 'writable')
        with self.assertRaises(Refusal):
            recover.arm(self.ids)
        self.assertFalse(self.binding.exists())
