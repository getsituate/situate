from contextlib import nullcontext
import io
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

    def restore(self, previous, failed):
        self.add(previous, failed)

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
        self.hosts = Mock(spec=delivery.Hosts, slots={1, 2})
        self.finish = Mock()
        self.hosts.downloads.return_value = nullcontext(self.finish)
        def drain(server, finish=None):
            self.assertNotIn(server, self.lb.targets)
            if finish:
                finish('draining', timeout=300)
        self.hosts.drain.side_effect = drain

    def cutover(self):
        switch(self.lb, self.hosts, 1, 2, 'old', 'new')

    def test_only_drain_after_both_roles_have_been_observed(self):
        order = []
        self.hosts.public.side_effect = lambda: order.append(self.lb.targets.copy())
        self.cutover()
        self.assertEqual(order, [{1}, {1, 2}, {2}, {2}])
        self.assertEqual([call.args[0] for call in self.finish.call_args_list], ['withdrawn', 'draining'])
        self.hosts.drain.assert_called_once_with(1, self.finish)
        self.assertEqual(self.lb.history, [{1, 2}, {2}])

    def test_download_interrupted_by_withdrawal_restores_the_predecessor(self):
        def finish(*_, **kwargs):
            self.assertEqual(self.lb.targets, {2})
            self.hosts.drain.assert_not_called()
            raise Refused("truncated")
        self.finish.side_effect = finish
        with self.assertRaisesRegex(Refused, 'restored'):
            self.cutover()
        self.assertEqual(self.lb.targets, {1})
        self.hosts.drain.assert_called_once_with(2)

    def test_transfer_failure_during_drain_does_not_readmit_stopping_stack(self):
        self.finish.side_effect = [None, Refused('truncated during drain')]
        with self.assertRaisesRegex(Refused, 'during drain'):
            self.cutover()
        self.assertEqual(self.lb.history, [{1, 2}, {2}])
        self.hosts.drain.assert_called_once_with(1, self.finish)

    def test_lost_publication_lock_stops_before_removal(self):
        self.hosts.assert_fenced.side_effect = [None, RuntimeError('lock lost')]
        with self.assertRaisesRegex(RuntimeError, 'lock lost'):
            self.cutover()
        self.assertEqual(self.lb.targets, {1, 2})
        self.hosts.drain.assert_not_called()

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

    def test_failed_sole_target_can_be_replaced_without_waiting_for_its_health(self):
        def check(expected, healthy):
            self.assertEqual(expected, self.lb.targets)
            return len(self.lb.history) < 2 or healthy == {1}
        self.lb.check = check
        with self.assertRaisesRegex(Refused, 'restored'):
            self.cutover()
        self.assertEqual(self.lb.history, [{1, 2}, {2}, {1, 2}, {1}])
        self.hosts.drain.assert_called_once_with(2)

    @patch('rollout.time.monotonic', side_effect=[0, 121])
    def test_health_timeout_withdraws_and_drains_rejected_candidate(self, _):
        self.lb.check = lambda expected, healthy: expected == self.lb.targets and healthy == {1}
        with self.assertRaisesRegex(Refused, 'health checks'):
            self.cutover()
        self.assertEqual(self.lb.history, [{1, 2}, {1}])
        self.hosts.drain.assert_called_once_with(2)

    def test_no_drain_if_neither_target_is_healthy(self):
        self.lb.check = lambda *_: False
        with self.assertRaisesRegex(RuntimeError, 'lost health'):
            self.cutover()
        self.assertEqual(self.lb.targets, {1, 2})
        self.hosts.drain.assert_not_called()
        with self.assertRaises(Refused):
            wait_healthy(self.lb, 2, 1, restoring=True, timeout=0)
        self.assertEqual(self.lb.targets, {1, 2})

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
        self.hosts.drain.assert_called_once_with(1, self.finish)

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
             patch.object(delivery, 'Hosts', autospec=True) as hosts, patch.object(delivery, 'promote') as promote, \
             patch.object(delivery.deploy, 'main_only'), patch.object(delivery.deploy, 'api') as branch, \
             patch.object(delivery.sys, 'stdin', io.StringIO('no\npromote\npromote\n')), \
             patch.object(delivery.sys, 'stdout', io.StringIO()) as output:
            branch.return_value = {'protected': True, 'commit': {'sha': env['GITHUB_SHA']}}
            state = hosts.return_value
            state.state = 3
            state.evidence = {'siteSha256': 'initial'}
            with self.assertRaisesRegex(Refused, 'Missing deployment'):
                delivery.main('promote', env)
            self.assertEqual(output.getvalue(), 'locked\n')
            promote.assert_not_called()
            state.remote.assert_not_called()
            state.publication.return_value = {'siteSha256': 'different'}
            with self.assertRaisesRegex(Refused, 'Publication changed'):
                delivery.main('promote', env)
            state.remote.assert_not_called()
            state.publication.return_value = state.evidence
            delivery.main('promote', env)
            self.assertEqual(output.getvalue(), 'locked\nlocked\nlocked\ncomplete\n')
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
