import json
import unittest
from unittest.mock import Mock, call, patch

from hetzner import Balancer


def target(server):
    return {'type': 'server', 'server': {'id': server}, 'use_private_ip': True,
            'health_status': [{'listen_port': port, 'status': 'healthy'} for port in (80, 443)]}


def snapshot(*servers):
    return {'load_balancer': {
        'id': 7, 'private_net': [{'network': 9}],
        'services': [{'listen_port': port, 'destination_port': port, 'protocol': 'tcp',
                      'proxyprotocol': True, 'health_check': {
                          'protocol': 'http', 'port': 80, 'http': {
                              'domain': 'getsituate.com', 'path': '/healthz', 'status_codes': ['200']}
                      }} for port in (80, 443)],
        'targets': [target(server) for server in servers],
    }}


def candidate():
    return {'server': {'id': 2, 'private_net': [{'network': 9}]}}


def action(command='add_target', status='success'):
    return {'action': {'command': command, 'id': 42, 'status': status,
                       'resources': [{'type': 'load_balancer', 'id': 7}]}}


def inventory():
    lb = snapshot(1)
    lb['load_balancer']['private_net'][0]['ip'] = '10.0.0.7'
    lb['load_balancer']['public_net'] = {
        'enabled': True, 'ipv4': {'ip': '192.0.2.7'}, 'ipv6': {'ip': '2001:db8::7'},
    }
    servers = [{'server': {'id': server, 'private_net': [{'network': 9, 'ip': f'10.0.0.{server}'}],
                           'public_net': {'ipv4': {'ip': f'192.0.2.{server}', 'blocked': False}},
                           'volumes': [12, 11] if server == 3 else []}} for server in (1, 2, 3)]
    def volume(identifier, role):
        return {'volume': {'id': identifier, 'server': 3, 'name': f'getsituate-{role}-fixture',
                           'labels': {'application': 'getsituate', 'environment': 'production'},
                           'location': {'name': 'nbg1'}, 'protection': {'delete': True}}}
    return [lb, *servers, volume(11, 'publication'), volume(12, 'backend')]


class BalancerTests(unittest.TestCase):
    def setUp(self):
        self.request = Mock()
        self.lb = Balancer('synthetic', 7, 9, request=self.request)
        self.now = 0
        self.enterContext(patch('hetzner.time.monotonic', side_effect=lambda: self.now))
        self.enterContext(patch('hetzner.time.sleep', side_effect=self.advance))

    def advance(self, seconds):
        self.now += seconds

    def writes(self):
        return [args[2:4] for args, _ in self.request.call_args_list if args[1] == 'POST']

    def test_current_requires_one_known_healthy_target(self):
        self.request.return_value = snapshot(2)
        self.assertEqual(self.lb.current({1, 2}), 2)
        unhealthy = snapshot(1)
        unhealthy['load_balancer']['targets'][0]['health_status'].pop()
        for data in [snapshot(), snapshot(3), snapshot(1, 2), unhealthy]:
            self.request.return_value = data
            with self.assertRaises(RuntimeError):
                self.lb.current({1, 2})

    def verify(self):
        self.lb.verify('192.0.2.7', '2001:db8:0::7', {i: f'192.0.2.{i}' for i in (1, 2, 3)}, 3,
                       {11: 'publication', 12: 'backend'})

    def test_verifies_public_addresses_and_both_sides_of_volume_attachments(self):
        self.request.side_effect = inventory()
        self.verify()
        self.assertEqual([args[2] for args, _ in self.request.call_args_list], [
            'load_balancers/7', 'servers/1', 'servers/2', 'servers/3', 'volumes/11', 'volumes/12'])
        self.assertEqual(self.writes(), [])

    def test_refuses_inventory_drift(self):
        for path, replacement in [
            ((0, 'load_balancer', 'public_net', 'enabled'), False),
            ((0, 'load_balancer', 'public_net', 'ipv4', 'ip'), '192.0.2.8'),
            ((0, 'load_balancer', 'public_net', 'ipv6', 'ip'), '2001:db8::8'),
            ((1, 'server', 'private_net', 0, 'ip'), '10.0.0.7'),
            ((1, 'server', 'id'), 2), ((1, 'server', 'volumes'), [11]),
            ((2, 'server', 'public_net', 'ipv4', 'ip'), '192.0.2.1'),
            ((3, 'server', 'public_net', 'ipv4', 'blocked'), True),
            ((3, 'server', 'private_net'), [{'network': 8}]),
            ((3, 'server', 'volumes'), [12, 13]), ((3, 'server', 'volumes'), [11, 11, 12]),
            ((4, 'volume', 'protection', 'delete'), False),
            ((4, 'volume', 'labels', 'environment'), 'test'),
            ((5, 'volume', 'location', 'name'), 'other'),
            ((5, 'volume', 'name'), 'getsituate-publication-duplicate'),
            ((4, 'volume', 'server'), None), ((5, 'volume', 'id'), 11), ((5, 'volume', 'server'), 2),
        ]:
            with self.subTest(path=path), self.assertRaises(RuntimeError):
                data = inventory()
                item = data
                for key in path[:-1]:
                    item = item[key]
                item[path[-1]] = replacement
                self.request.side_effect = data
                self.verify()
        self.assertEqual(self.writes(), [])

    def test_exact_health_subset(self):
        data = snapshot(1, 2)
        self.request.return_value = data
        self.assertTrue(self.lb.check({1, 2}, {1, 2}))
        second = data['load_balancer']['targets'][1]
        for status in ('unhealthy', 'unknown', None):
            for index in (0, 1):
                second.update(target(2))
                second['health_status'][index]['status'] = status
                self.assertFalse(self.lb.check({1, 2}, {1, 2}))
                self.assertTrue(self.lb.check({1, 2}, {1}))
        for incomplete in ([], None, [{'listen_port': 443, 'status': 'healthy'}]):
            second['health_status'] = incomplete
            self.assertFalse(self.lb.check({1, 2}, {2}))

    def test_invalid_selection_never_contacts_provider(self):
        for bad in (True, 1.0, '1', 0, -1):
            with self.assertRaises(RuntimeError):
                Balancer('synthetic', bad, 9)
            with self.assertRaises(RuntimeError):
                self.lb.add(bad, 2)
            with self.assertRaises(RuntimeError):
                self.lb.remove(2, bad)
        for expected, healthy in [([], []), ([1], [2]), ([1, 2, 3], [1])]:
            with self.assertRaises(RuntimeError):
                self.lb.check(expected, healthy)
        with self.assertRaises(RuntimeError):
            self.lb.add(1, 1)
        with self.assertRaises(RuntimeError):
            self.lb.remove(1, 1)
        self.request.assert_not_called()

    def test_rejects_unexpected_topology(self):
        for change in [
            {'id': 8}, {'private_net': [{'network': 8}]},
            {'private_net': [{'network': 9}, {'network': 10}]},
            {'services': []}, {'targets': []}, {'targets': [target(2)]},
            {'targets': [target(1), target(2)]}, {'targets': [target(1)] * 2},
            {'targets': [dict(target(1), type='label_selector')]},
            {'targets': [dict(target(1), use_private_ip=1)]},
            {'targets': [target(True)]},
            {'targets': [dict(target(1), health_status=[{'listen_port': 80}] * 2)]},
        ]:
            with self.subTest(change=change), self.assertRaises(RuntimeError):
                self.request.return_value = snapshot(1)
                self.request.return_value['load_balancer'].update(change)
                self.lb.check({1}, {1})
        for change in [{'protocol': 'https'}, {'proxyprotocol': False}, {'destination_port': 8080},
                       {'health_check': {'protocol': 'tcp'}}, {'listen_port': 443, 'destination_port': 443}]:
            with self.subTest(change=change), self.assertRaises(RuntimeError):
                self.request.return_value = snapshot(1)
                self.request.return_value['load_balancer']['services'][0].update(change)
                self.lb.check({1}, {1})

    def test_refuses_unsafe_changes(self):
        for server in [{'id': 3}, {'private_net': [{'network': 10}]}]:
            data = candidate()
            data['server'].update(server)
            self.request.side_effect = [data]
            with self.assertRaises(RuntimeError):
                self.lb.add(2, 1)
        for servers in [(1,), (1, 2)]:
            data = snapshot(*servers)
            data['load_balancer']['targets'][0]['health_status'] = []
            self.request.side_effect = [candidate(), data]
            with self.assertRaises(RuntimeError):
                self.lb.add(2, 1)
            self.request.side_effect = [data]
            with self.assertRaises(RuntimeError):
                self.lb.remove(2, 1)
        self.assertEqual(self.writes(), [])

    def test_waits_for_action_and_membership_not_candidate_health(self):
        overlap = snapshot(2, 1)
        overlap['load_balancer']['targets'][0]['health_status'] = None
        self.request.side_effect = [candidate(), snapshot(1), action(status='running'), action(),
                                    snapshot(1), overlap, overlap, action('remove_target'), overlap, snapshot(1)]
        self.lb.add(2, 1)
        self.lb.remove(2, 1)
        self.assertEqual(self.writes(), [
            ('load_balancers/7/actions/add_target', {'type': 'server', 'server': {'id': 2}, 'use_private_ip': True}),
            ('load_balancers/7/actions/remove_target', {'type': 'server', 'server': {'id': 2}}),
        ])
        self.assertEqual(self.request.call_args_list[0], call('synthetic', 'GET', 'servers/2', None, 15))
        self.assertEqual(self.request.call_args_list[3], call('synthetic', 'GET', 'load_balancers/actions/42', None, 15))
        self.assertEqual(self.request.call_args_list[-1], call('synthetic', 'GET', 'load_balancers/7', None, 15))
        self.assertEqual(self.request.call_count, 10)

    def test_confirmed_withdrawal_can_be_reversed_when_remaining_target_fails(self):
        failed = snapshot(1)
        failed['load_balancer']['targets'][0]['health_status'] = []
        both = snapshot(1, 2)
        both['load_balancer']['targets'][0]['health_status'] = []
        self.request.side_effect = [snapshot(1, 2), action('remove_target'), failed,
                                    candidate(), failed, action(), both, both]
        self.lb.remove(2, 1)
        self.lb.restore(2, 1)
        self.assertTrue(self.lb.check({1, 2}, {2}))
        self.assertEqual(len(self.writes()), 2)
        self.request.side_effect = [candidate(), snapshot(3)]
        with self.assertRaises(RuntimeError):
            self.lb.restore(2, 1)
        self.assertEqual(len(self.writes()), 2)

    def test_uncertain_write_blocks_further_changes(self):
        unhealthy = snapshot(1, 2)
        unhealthy['load_balancer']['targets'][0]['health_status'] = []
        wrong_server = action()
        wrong_server['action']['resources'].append({'type': 'server', 'id': 3})
        for responses in [
            [wrong_server],
            [TimeoutError('synthetic')], [{}], [action(status='error')], [action(status='unknown')],
            [action('remove_target')], [action(status='running'), TimeoutError('synthetic')],
            [action(status='running'), {'action': dict(action()['action'], id=43)}],
            [{'action': dict(action()['action'], resources=[{'type': 'load_balancer', 'id': 8}])}],
            [action(), snapshot(1, 3)], [action(), unhealthy], [action(), TimeoutError('synthetic')],
        ]:
            with self.subTest(responses=responses):
                self.request.reset_mock()
                lb = Balancer('synthetic', 7, 9, request=self.request)
                self.request.side_effect = [candidate(), snapshot(1), *responses]
                with self.assertRaises(RuntimeError) as error:
                    lb.add(2, 1)
                self.assertNotIn('synthetic', str(error.exception))
                with self.assertRaisesRegex(RuntimeError, 'Reconcile'):
                    lb.remove(1, 2)
                self.assertEqual(len(self.writes()), 1)

    def test_limits_action_and_convergence_waits(self):
        for stalled in (True, False):
            self.now = 0
            self.request.reset_mock()
            lb = Balancer('synthetic', 7, 9, request=self.request)
            self.request.side_effect = [snapshot(1, 2)] + (
                [action('remove_target', 'running')] * 65 if stalled else
                [action('remove_target')] + [snapshot(1, 2)] * 65)
            with self.assertRaisesRegex(RuntimeError, 'timed out'):
                lb.remove(1, 2)
            self.assertEqual(self.now, 120)
            self.assertEqual(len(self.writes()), 1)

    @patch('hetzner.http.client.HTTPSConnection')
    def test_bounded_direct_http(self, connection):
        client = connection.return_value
        response = client.getresponse.return_value
        response.status = 200
        response.read.return_value = json.dumps(snapshot(1)).encode()
        lb = Balancer('synthetic', 7, 9)
        self.assertTrue(lb.check({1}, {1}))
        connection.assert_called_once_with('api.hetzner.cloud', timeout=15)
        client.request.assert_called_once_with('GET', '/v1/load_balancers/7', None, {
            'Authorization': 'Bearer synthetic', 'Content-Type': 'application/json'})
        response.read.assert_called_once_with(2_000_001)
        for status, body in [(302, b'synthetic'), (429, b'synthetic'), (200, b'synthetic'),
                             (200, b' ' * 2_000_001)]:
            response.status = status
            response.read.return_value = body
            with self.assertRaises(RuntimeError) as error:
                lb.check({1}, {1})
            self.assertNotIn('synthetic', str(error.exception))
        self.assertEqual(client.close.call_count, 5)


if __name__ == '__main__':
    unittest.main()
