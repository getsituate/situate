import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import Mock

from api_rollout import DIGEST_KEYS, Handoff, HetznerHandoff


SCOPE = 'sit-ci-37-2'
OLD = ('192.0.2.10', '2001:db8:10::1')
NEW = ('192.0.2.20', '2001:db8:20::1')
VOLUME = 'volumes/30'
ZONE = 'zones/40'
A = f'{ZONE}/rrsets/@/A'
AAAA = f'{ZONE}/rrsets/@/AAAA'
WRITES = [
    (f'{VOLUME}/actions/detach', {}),
    (f'{VOLUME}/actions/attach', {'server': 20, 'automount': False}),
    (f'{A}/actions/set_records', {'records': [{'value': NEW[0]}]}),
    (f'{AAAA}/actions/set_records', {'records': [{'value': NEW[1]}]}),
]


class Cloud:
    scope = SCOPE

    def __init__(self):
        self.attached = 10
        self.routes = list(OLD)
        self.running = []
        self.writes = []
        self.image = 50
        self.volume_label = SCOPE
        self.zone_name = f'situate-{SCOPE}.net'
        self.lose_reply = False
        self.no_effect = False

    def call(self, method, path, body=None):
        if method == 'POST':
            index = [row[0] for row in WRITES].index(path)
            self.writes.append((path, body))
            if not self.no_effect:
                if index == 0:
                    self.attached = None
                elif index == 1:
                    self.attached = body['server']
                else:
                    self.routes[index - 2] = body['records'][0]['value']
            if self.lose_reply:
                raise TimeoutError('Lost the response after the action took effect.')
            return {'action': {'id': index + 1}}
        if method != 'GET':
            raise AssertionError(method)
        if path in {f'{kind}/actions?status=running&per_page=1' for kind in ('servers', 'volumes', 'zones')}:
            return {'actions': self.running}
        if path == VOLUME:
            return {'volume': {'id': 30, 'name': f'{SCOPE}-publication', 'server': self.attached,
                               'labels': {'rehearsal': self.volume_label}}}
        if path == ZONE:
            return {'zone': {'id': 40, 'name': self.zone_name, 'mode': 'primary', 'labels': {'rehearsal': SCOPE}}}
        if path in (A, AAAA):
            index = (A, AAAA).index(path)
            return {'rrset': {'name': '@', 'type': ('A', 'AAAA')[index], 'records': [{'value': self.routes[index]}]}}
        if path in ('servers/10', 'servers/20'):
            old = path == 'servers/10'
            v4, v6 = OLD if old else NEW
            return {'server': {'id': 10 if old else 20, 'name': f'{SCOPE}-' + ('old' if old else 'new'),
                               'status': 'running', 'image': {'id': self.image}, 'labels': {'rehearsal': SCOPE},
                               'public_net': {'ipv4': {'ip': v4}, 'ipv6': {'ip': v6.removesuffix('1') + '/64'}}}}
        raise AssertionError(path)

    def wait_action(self, action):
        if not action['id'] > 0:
            raise AssertionError(action)


class ApiHandoffTest(unittest.TestCase):
    def setUp(self):
        scratch = tempfile.TemporaryDirectory()
        self.addCleanup(scratch.cleanup)
        self.path = Path(scratch.name) / 'handoff.json'
        self.proof = Handoff(SCOPE, 10, 20, 30, 40, 50, OLD, NEW, ('a' * 64, 'b' * 64, 'c' * 64))
        self.proof.save(self.path)
        self.cloud = Cloud()
        self.fenced = Mock()
        self.candidate = Mock()
        self.routed = Mock()

    def advance(self):
        return HetznerHandoff(self.cloud, Handoff.load(self.path)).advance(self.fenced, self.candidate, self.routed)

    def test_recovers_lost_response_at_each_provider_mutation(self):
        for count in range(1, 5):
            self.cloud.lose_reply = True
            with self.assertRaises(TimeoutError):
                self.advance()
            self.assertEqual(self.cloud.writes, WRITES[:count])
        self.cloud.lose_reply = False
        self.assertEqual(self.advance(), 'complete')
        self.assertEqual(self.advance(), 'complete')
        self.assertEqual(self.cloud.writes, WRITES)
        self.assertEqual(self.candidate.call_count, 4)
        self.candidate.assert_called_with(dict(zip(DIGEST_KEYS, self.proof.digests)))
        self.routed.assert_called_with(NEW)
        self.assertEqual(self.fenced.call_count, 6)

    def test_rejects_unexpected_live_inventory_or_action(self):
        for attributes in (
                {'attached': 999}, {'attached': None, 'routes': list(NEW)},
                {'attached': 20, 'routes': [OLD[0], NEW[1]]},
                {'routes': ['192.0.2.99', OLD[1]]}, {'running': [{'id': 101}]},
                {'image': 999}, {'volume_label': 'other-run'}, {'zone_name': 'getsituate.com'}):
            with self.subTest(attributes=attributes):
                self.cloud = Cloud()
                vars(self.cloud).update(attributes)
                with self.assertRaises(ValueError):
                    self.advance()
                self.assertEqual(self.cloud.writes, [])

    def test_requires_fencing_and_a_verified_candidate_before_mutating(self):
        self.fenced.side_effect = ValueError('Old host still serving')
        with self.assertRaisesRegex(ValueError, 'still serving'):
            self.advance()
        self.assertEqual(self.cloud.writes, [])
        self.fenced.side_effect = None
        self.assertEqual(self.advance(), 'detached')
        self.assertEqual(self.advance(), 'attached')
        self.candidate.side_effect = ValueError('Publication digest differs')
        with self.assertRaisesRegex(ValueError, 'digest differs'):
            self.advance()
        self.assertEqual(self.cloud.writes, WRITES[:2])

    def test_unexpected_requested_phase_stops_before_candidate_start_or_dns_writes(self):
        self.cloud.attached = 20
        handoff = HetznerHandoff(self.cloud, Handoff.load(self.path))
        with self.assertRaisesRegex(ValueError, 'outside the requested'):
            handoff.advance(self.fenced, self.candidate, self.routed, allowed=('routed-AAAA', 'complete'))
        self.candidate.assert_not_called()
        self.assertEqual(self.cloud.writes, [])

    def test_requires_routed_probe_before_completion_without_repeating_dns_writes(self):
        for result in ('detached', 'attached', 'routed-A', 'routed-AAAA'):
            self.assertEqual(self.advance(), result)
        self.routed.side_effect = ValueError('HTTPS did not match')
        with self.assertRaisesRegex(ValueError, 'did not match'):
            self.advance()
        self.routed.side_effect = None
        self.assertEqual(self.advance(), 'complete')
        self.assertEqual(self.cloud.writes, WRITES)

    def test_checks_again_after_a_host_probe_and_after_acknowledgment(self):
        def changed_attachment():
            self.cloud.attached = 999

        self.fenced.side_effect = changed_attachment
        with self.assertRaisesRegex(ValueError, 'changed before'):
            self.advance()
        self.assertEqual(self.cloud.writes, [])
        self.cloud.attached = 10
        self.fenced.side_effect = None
        self.cloud.no_effect = True
        with self.assertRaisesRegex(ValueError, 'did not confirm'):
            self.advance()
        self.assertEqual(self.cloud.writes, WRITES[:1])

    def test_receipt_is_bound_to_the_run_private_and_never_replaced(self):
        self.assertEqual(self.path.stat().st_mode & 0o777, 0o600)
        with self.assertRaises(FileExistsError):
            self.proof.save(self.path)
        self.cloud.scope = 'sit-ci-38-1'
        with self.assertRaisesRegex(ValueError, 'different rehearsal'):
            self.advance()
        self.assertEqual(self.cloud.writes, [])
        data = json.loads(self.path.read_text())
        data['scope'] = 'sit-prod-37-2'
        self.path.write_text(json.dumps(data))
        with self.assertRaisesRegex(ValueError, 'isolated'):
            self.advance()
        self.assertEqual(self.cloud.writes, [])
