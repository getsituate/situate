"""Manage private server membership on one existing Hetzner load balancer."""

import http.client
import ipaddress
import json
import time


_PORTS = {80, 443}
_MAX_BYTES = 2_000_000


def _require(condition, message):
    if not condition:
        raise RuntimeError(message)


def _id(value):
    _require(type(value) is int and value > 0, 'Expected a positive integer Hetzner ID.')
    return value


def _object(value):
    _require(isinstance(value, dict), 'Expected a Hetzner object.')
    return value


def _items(value):
    _require(isinstance(value, list), 'Expected a Hetzner list.')
    return [_object(item) for item in value]


def _request(token, method, path, payload, timeout):
    # A direct connection neither follows redirects nor forwards credentials to proxies.
    connection = http.client.HTTPSConnection('api.hetzner.cloud', timeout=timeout)
    try:
        headers = {'Authorization': f'Bearer {token}', 'Content-Type': 'application/json'}
        body = json.dumps(payload).encode() if payload is not None else None
        connection.request(method, '/v1/' + path, body, headers)
        response = connection.getresponse()
        if response.status not in (200, 201):
            raise RuntimeError(f'Hetzner {method} failed (HTTP {response.status}).')
        data = response.read(_MAX_BYTES + 1)
        _require(len(data) <= _MAX_BYTES, 'Hetzner response too large.')
        return json.loads(data)
    finally:
        connection.close()


def _address(value, version):
    _require(isinstance(value, str) and '%' not in value, 'Expected a public IP address.')
    try:
        address = ipaddress.ip_address(value)
    except ValueError:
        raise RuntimeError('Invalid public IP address.') from None
    _require(address.version == version, 'Unexpected IP address family.')
    return address


def _ready(target):
    ports = set()
    health_status = target.get('health_status')
    if health_status is None:
        return False
    ready = True
    for health in _items(health_status):
        port = health.get('listen_port')
        _require(type(port) is int and port in _PORTS and port not in ports,
                 'Unexpected or duplicate target health port.')
        ports.add(port)
        ready = ready and health.get('status') == 'healthy'
    return ports == _PORTS and ready


class Balancer:
    def __init__(self, token, load_balancer_id, network_id, *, request=_request):
        _require(isinstance(token, str) and token.isascii() and token.isprintable()
                 and token and not any(c.isspace() for c in token), 'Invalid Hetzner token.')
        self._token = token
        self._request = request
        self._network = _id(network_id)
        self._balancer = _id(load_balancer_id)
        self._path = f'load_balancers/{self._balancer}'
        self._pending = False

    def _call(self, path, payload=None, deadline=None):
        method = 'GET' if payload is None else 'POST'
        timeout = 15 if deadline is None else min(15, deadline - time.monotonic())
        _require(timeout > 0, 'Hetzner operation timed out.')
        try:
            result = self._request(self._token, method, path, payload, timeout)
        except (OSError, http.client.HTTPException, ValueError, RecursionError):
            raise RuntimeError(f'Hetzner {method} response could not be confirmed.') from None
        if deadline is not None:
            _require(time.monotonic() < deadline, 'Hetzner operation timed out.')
        return _object(result)

    def _network_matches(self, resource):
        networks = _items(resource.get('private_net'))
        _require(len(networks) == 1 and _id(networks[0].get('network')) == self._network,
                 'Unexpected Hetzner private network.')

    def _server(self, server_id):
        server = _object(self._call(f'servers/{server_id}').get('server'))
        _require(_id(server.get('id')) == server_id, 'Unexpected server.')
        self._network_matches(server)
        return server

    def _load_balancer(self, deadline=None):
        lb = _object(self._call(self._path, deadline=deadline).get('load_balancer'))
        _require(_id(lb.get('id')) == self._balancer, 'Unexpected load balancer.')
        self._network_matches(lb)
        ports = set()
        for service in _items(lb.get('services')):
            port = service.get('listen_port')
            _require(type(port) is int and port in _PORTS and port not in ports
                     and type(service.get('destination_port')) is int and service['destination_port'] == port
                     and service.get('protocol') == 'tcp' and service.get('proxyprotocol') is True,
                     'Unexpected load balancer service.')
            probe = _object(service.get('health_check'))
            http = _object(probe.get('http'))
            _require(probe.get('protocol') == 'http' and probe.get('port') == 80
                     and http.get('domain') == 'getsituate.com' and http.get('path') == '/healthz'
                     and http.get('status_codes') == ['200'],
                     'Target health must check application readiness, not just a TCP listener.')
            ports.add(port)
        _require(ports == _PORTS, 'Missing load balancer service.')
        return lb

    def _snapshot(self, deadline=None):
        targets = {}
        for target in _items(self._load_balancer(deadline).get('targets')):
            _require(target.get('type') == 'server' and target.get('use_private_ip') is True,
                     'Expected a private server target.')
            server = _id(_object(target.get('server')).get('id'))
            _require(server not in targets, 'Duplicate load balancer target.')
            targets[server] = _ready(target)
        return targets

    def verify(self, load_balancer_ipv4, load_balancer_ipv6, servers, state_id, volumes):
        _require(isinstance(servers, dict) and len(servers) == 3 and _id(state_id) in servers,
                 'Expected two application servers and one state server.')
        addresses = {_id(key): _address(value, 4) for key, value in servers.items()}
        _require(isinstance(volumes, dict) and len(volumes) == 2
                 and set(volumes.values()) == {'publication', 'backend'}, 'Expected two distinct state volumes.')
        for volume_id in volumes:
            _id(volume_id)
        ipv4 = _address(load_balancer_ipv4, 4)
        ipv6 = _address(load_balancer_ipv6, 6)
        _require(len({ipv4, *addresses.values()}) == 4, 'Public IPv4 addresses must be distinct.')
        lb = self._load_balancer()
        private = {'balancer': str(_address(lb['private_net'][0].get('ip'), 4))}
        public = _object(lb.get('public_net'))
        _require(public.get('enabled') is True
                 and _address(_object(public.get('ipv4')).get('ip'), 4) == ipv4
                 and _address(_object(public.get('ipv6')).get('ip'), 6) == ipv6,
                 'Unexpected load balancer public addresses.')
        for server_id, address in addresses.items():
            server = self._server(server_id)
            private[server_id] = str(_address(server['private_net'][0].get('ip'), 4))
            binding = _object(_object(server.get('public_net')).get('ipv4'))
            _require(_address(binding.get('ip'), 4) == address and binding.get('blocked') is False,
                     'Unexpected or blocked server IPv4 address.')
            attached = server.get('volumes')
            expected = set(volumes) if server_id == state_id else set()
            _require(isinstance(attached, list) and len(attached) == len(expected)
                     and {_id(item) for item in attached} == expected, 'Unexpected server volumes.')
        for volume_id in sorted(volumes):
            volume = _object(self._call(f'volumes/{volume_id}').get('volume'))
            prefix = 'getsituate-' + volumes[volume_id] + '-'
            labels = _object(volume.get('labels'))
            name = volume.get('name')
            _require(_id(volume.get('id')) == volume_id and _id(volume.get('server')) == state_id
                     and isinstance(name, str) and name.startswith(prefix) and len(name) > len(prefix)
                     and labels.get('application') == 'getsituate' and labels.get('environment') == 'production'
                     and _object(volume.get('location')).get('name') == 'nbg1'
                     and _object(volume.get('protection')).get('delete') is True,
                     'Unexpected state volume identity, protection or attachment.')
        _require(len(set(private.values())) == 4, 'Private addresses must be distinct.')
        return private

    def current(self, allowed):
        allowed = {_id(server) for server in allowed}
        _require(len(allowed) == 2, 'Expected two distinct application servers.')
        targets = self._snapshot()
        _require(len(targets) == 1 and targets.keys() <= allowed, 'Expected one known target.')
        server = next(iter(targets))
        _require(targets[server], 'Current target is not healthy on both ports.')
        return server

    def check(self, expected, healthy):
        expected = {_id(server) for server in expected}
        healthy = {_id(server) for server in healthy}
        _require(1 <= len(expected) <= 2 and healthy <= expected, 'Invalid target selection.')
        targets = self._snapshot()
        _require(targets.keys() == expected, 'Unexpected load balancer targets.')
        return all(targets[server] for server in healthy)

    def add(self, server_id, current_id):
        _require(_id(server_id) != _id(current_id), 'Expected two distinct servers.')
        self._server(server_id)
        self._change('add_target', server_id, current_id, {current_id}, {current_id, server_id})

    def restore(self, server_id, failed_id):
        # Restoring a privately verified predecessor only adds capacity. The sole
        # remaining target may already be down, but membership must still be exact.
        _require(_id(server_id) != _id(failed_id), 'Expected two distinct servers.')
        self._server(server_id)
        self._change('add_target', server_id, None, {failed_id}, {failed_id, server_id})

    def remove(self, server_id, remaining_id):
        _require(_id(server_id) != _id(remaining_id), 'Expected two distinct servers.')
        self._change('remove_target', server_id, remaining_id, {remaining_id, server_id}, {remaining_id})

    def _change(self, command, server, serving, before, after):
        _require(not self._pending, 'Reconcile the previous target change before continuing.')
        required = {serving} if serving is not None else set()
        _require(self.check(before, required), 'Serving target is not healthy on both ports.')
        payload = {'type': 'server', 'server': {'id': server}}
        if command == 'add_target':
            payload['use_private_ip'] = True
        deadline = time.monotonic() + 120
        self._pending = True
        result = self._call(f'{self._path}/actions/{command}', payload, deadline)
        self._wait_action(result, command, server, deadline)
        while True:
            targets = self._snapshot(deadline)
            _require(targets.keys() in (before, after), 'Unexpected targets during convergence.')
            # After a removal we need a definitive membership result even if the remaining
            # target has failed: only then may the caller restore the predecessor.
            if command == 'add_target' and serving is not None:
                _require(targets[serving], 'Serving target lost health during the change.')
            if targets.keys() == after:
                self._pending = False
                return
            time.sleep(2)

    def _wait_action(self, result, command, server, deadline):
        action_id = _id(_object(result.get('action')).get('id'))
        while True:
            action = _object(result.get('action'))
            _require(_id(action.get('id')) == action_id and action.get('command') == command,
                     'Unexpected Hetzner action.')
            resources = _items(action.get('resources'))
            balancers = [_id(item.get('id')) for item in resources if item.get('type') == 'load_balancer']
            servers = [_id(item.get('id')) for item in resources if item.get('type') == 'server']
            _require(balancers == [self._balancer] and servers in ([], [server]),
                     'Unexpected Hetzner action resources.')
            if action.get('status') == 'success' and action.get('error') is None:
                return
            _require(action.get('status') == 'running', 'Hetzner target action did not succeed.')
            time.sleep(2)
            result = self._call(f'load_balancers/actions/{action_id}', deadline=deadline)
