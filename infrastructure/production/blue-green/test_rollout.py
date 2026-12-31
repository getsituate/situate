import socket
import unittest
from unittest.mock import Mock, patch

import delivery
import public_probe
from rollout import Refused, switch, wait_healthy


class Balancer:
    def __init__(self):
        self.targets = {1}
        self.history = []

    def add(self, candidate, active):
        assert self.targets == {active}
        self.targets.add(candidate)
        self.history.append(self.targets.copy())

    def remove(self, active, candidate):
        assert self.targets == {active, candidate}
        self.targets.remove(active)
        self.history.append(self.targets.copy())

    def check(self, expected, healthy):
        assert self.targets == expected
        return healthy <= self.targets


class Cutover(unittest.TestCase):
    def setUp(self):
        self.lb = Balancer()
        self.hosts = Mock(slots={1, 2})
        self.hosts.drain.side_effect = lambda server: self.assertNotIn(server, self.lb.targets)

    def cutover(self):
        switch(self.lb, self.hosts, 1, 2, 'old', 'new')

    def test_only_drain_after_both_roles_have_been_observed(self):
        order = []
        self.hosts.public.side_effect = lambda: order.append(self.lb.targets.copy())
        self.cutover()
        self.assertEqual(order, [{1}, {1, 2}, {2}, {2}])
        self.hosts.drain.assert_called_once_with(1)
        self.assertEqual(self.lb.history, [{1, 2}, {2}])

    def test_candidate_probe_failure_cannot_displace_active(self):
        self.hosts.probe.side_effect = [None, Refused('candidate')]
        with self.assertRaisesRegex(Refused, 'candidate'):
            self.cutover()
        self.assertEqual(self.lb.targets, {1})
        self.assertFalse(self.lb.history)
        self.hosts.drain.assert_not_called()

    def test_admitted_candidate_with_a_bad_probe_is_removed_before_old_is_withdrawn(self):
        self.hosts.public.side_effect = [None, Refused('wrong feed'), None]
        with self.assertRaisesRegex(Refused, 'wrong feed'):
            self.cutover()
        self.assertEqual(self.lb.history, [{1, 2}, {1}])
        self.hosts.drain.assert_called_once_with(2)

    def test_failure_after_switch_restores_verified_predecessor_before_draining(self):
        self.hosts.public.side_effect = [None, None, Refused('wrong feed'), None]
        with self.assertRaisesRegex(Refused, 'restored'):
            self.cutover()
        self.assertEqual(self.lb.history, [{1, 2}, {2}, {1, 2}, {1}])
        self.hosts.drain.assert_called_once_with(2)

    def test_lost_provider_response_stops_without_another_write(self):
        def remove(active, _):
            self.lb.targets.remove(active)
            raise RuntimeError('lost response')
        self.lb.remove = remove
        with self.assertRaisesRegex(RuntimeError, 'lost response'):
            self.cutover()
        self.assertEqual(self.lb.targets, {2})
        self.hosts.drain.assert_not_called()

    def test_unhealthy_new_target_is_removed_only_when_old_is_healthy(self):
        for old_healthy in (True, False):
            lb = Balancer()
            lb.targets.add(2)
            lb.check = lambda _, healthy: old_healthy and healthy == {1}
            with self.assertRaises(Refused):
                wait_healthy(lb, 1, 2, timeout=0)
            self.assertEqual(lb.targets, {1} if old_healthy else {1, 2})

    @patch('delivery.observe')
    def test_qualified_pair_and_store_are_rechecked_before_switch(self, observe):
        store = {'schema': {'version': 1, 'fingerprint': 'f' * 64},
                 'catalog_fingerprint': 'f' * 64, 'postgres_version_num': 170001}
        observe.return_value = (1, 'old', store, 'bound')
        candidate = {'qualification': store, 'image_ref': 'new'}
        self.hosts.database.return_value = {**store, 'namespace': 'changed'}
        with self.assertRaisesRegex(Refused, 'identity changed'):
            delivery.promote(self.hosts, self.lb, 'bound', candidate, False)
        self.assertFalse(self.lb.history)
        self.hosts.database.return_value = store
        delivery.promote(self.hosts, self.lb, 'bound', candidate, False)
        self.assertEqual(self.lb.history, [{1, 2}, {2}])
        self.hosts.drain.assert_called_once_with(1)

    @patch('delivery.observe', return_value=(1, 'old', {}, 'bound'))
    def test_origin_only_change_does_not_touch_slots(self, _):
        delivery.promote(self.hosts, self.lb, 'bound', None, True)
        self.hosts.reload.assert_called_once()
        self.hosts.public.assert_called_once()
        self.hosts.stage.assert_not_called()
        self.assertEqual(self.lb.history, [])

    @patch('delivery.observe')
    def test_changed_store_or_format_blocks_all_writes(self, observe):
        def store(version):
            return {'schema': {'version': version, 'fingerprint': 'f' * 64},
                    'catalog_fingerprint': 'f' * 64, 'postgres_version_num': 170001}
        observe.return_value = (1, 'old', store(1), 'bound')
        for binding, version in [('changed', 1), ('bound', 2)]:
            with self.assertRaises(Refused):
                delivery.promote(self.hosts, self.lb, binding, {'qualification': store(version)}, True)
            self.hosts.reload.assert_not_called()
            self.hosts.stage.assert_not_called()
            self.assertFalse(self.lb.history)


class Publication(unittest.TestCase):
    def test_only_a_settled_promotion_can_update_the_release_marker(self):
        env = dict(HOSTING_TOPOLOGY='blue-green', BACKEND_ACTION='rollout', GITHUB_SHA='a' * 40,
                   BACKEND_VOLUME_ID='11', HCLOUD_TOKEN='synthetic', HOSTING_OPERATOR_KEY='key',
                   BLUE_GREEN_TARGET='inventory', REPLACE_APP='false', RELOAD_ORIGIN='true',
                   SELECTED_BINDING='bound')
        with patch.object(delivery, 'target', return_value=dict(backend_volume=11, balancer=1, network=2)), \
             patch.object(delivery, 'Hosts') as hosts, patch.object(delivery, 'promote') as promote, \
             patch.object(delivery.deploy, 'main_only'), patch.object(delivery.deploy, 'api') as branch:
            branch.return_value = {'protected': True, 'commit': {'sha': env['GITHUB_SHA']}}
            state = hosts.return_value
            state.evidence = {'siteSha256': 'initial'}
            state.publication.return_value = {'siteSha256': 'different'}
            with self.assertRaisesRegex(Refused, 'Publication changed'):
                delivery.main('promote', env)
            state.remote.assert_not_called()
            state.publication.return_value = state.evidence
            delivery.main('promote', env)
            self.assertEqual(promote.call_args.args[2:], ('bound', None, True))
            self.assertEqual(state.remote.call_args.args[-1], env['GITHUB_SHA'])
            self.assertIn('blue-green-revision', state.remote.call_args.args[-2])


class PublicEndpoints(unittest.TestCase):
    def test_mismatch_on_one_family_blocks_promotion(self):
        ipv4, ipv6 = '192.0.2.1', '2001:db8::1'
        def lookup(*_, **kwargs):
            self.assertEqual(kwargs, {'type': socket.SOCK_STREAM})
            return [(None, None, None, None, (addr, 443)) for addr in [ipv4, ipv6]]

        def request(url, *args):
            if url.endswith('/readyz'):
                return 404, b''
            if url.endswith('/events'):
                return 401, b''
            if broken and url.endswith('update.json') and args and ipv6 in args[-1]:
                return 200, b'wrong publication'
            return 200, b'{"version":"1.0.0"}'

        broken = False
        digest = public_probe.sha256(b'{"version":"1.0.0"}').hexdigest()
        public_probe.check(ipv4, ipv6, digest, digest, request, lookup)
        with self.assertRaisesRegex(RuntimeError, 'verified publication'):
            public_probe.check(ipv4, ipv6, '0' * 64, digest, request, lookup)
        broken = True
        with self.assertRaisesRegex(RuntimeError, 'differs'):
            public_probe.check(ipv4, ipv6, digest, digest, request, lookup)
