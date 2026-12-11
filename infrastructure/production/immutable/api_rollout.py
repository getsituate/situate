"""Resume an isolated Hetzner handoff from live attachments and apex records."""
from dataclasses import asdict, dataclass
import ipaddress
import json
import os
import re


RECORD_TYPES = ('A', 'AAAA')
SCOPE = re.compile(r'sit-ci-[0-9]{1,16}-[0-9]{1,3}')
DIGEST_KEYS = ('siteSha256', 'downloadSha256', 'updateSha256')


class HandoffError(ValueError):
    pass


def require(condition, message):
    if not condition:
        raise HandoffError(message)


def rehearsal_zone(scope):
    require(isinstance(scope, str) and SCOPE.fullmatch(scope), 'Expected a run-scoped isolated Hetzner project.')
    return f'situate-{scope}.net'


def resource_id(value):
    return type(value) is int and 0 < value < 10**16


def addresses(values):
    return tuple(str(ipaddress.ip_address(value)) for value in values)


@dataclass(frozen=True)
class Handoff:
    scope: str
    old: int
    candidate: int
    volume: int
    zone: int
    image: int
    old_addresses: tuple
    candidate_addresses: tuple
    digests: tuple

    def __post_init__(self):
        require(isinstance(self.scope, str) and SCOPE.fullmatch(self.scope),
                'Expected a run-scoped isolated Hetzner project.')
        require(all(map(resource_id, (self.old, self.candidate, self.volume, self.zone, self.image))) and
                self.old != self.candidate, 'Invalid handoff resource identities.')
        for pair in (self.old_addresses, self.candidate_addresses):
            require(len(pair) == 2 and tuple(ipaddress.ip_address(value).version for value in pair) == (4, 6),
                    'Expected one IPv4 and one IPv6 address per host.')
        require(all(old != new for old, new in zip(addresses(self.old_addresses), addresses(self.candidate_addresses))),
                'The hosts must have distinct addresses.')
        require(len(self.digests) == len(DIGEST_KEYS) and
                all(isinstance(digest, str) and re.fullmatch(r'[0-9a-f]{64}', digest) for digest in self.digests),
                'Invalid frozen publication digests.')

    def save(self, path):
        # An interrupted write leaves an unusable receipt rather than permission to repeat a handoff.
        with os.fdopen(os.open(path, os.O_CREAT | os.O_EXCL | os.O_WRONLY, 0o600), 'w') as stream:
            json.dump(asdict(self), stream)
            stream.write('\n')
            stream.flush()
            os.fsync(stream.fileno())
        parent = os.open(path.parent, os.O_RDONLY | os.O_DIRECTORY)
        try:
            os.fsync(parent)
        finally:
            os.close(parent)

    @classmethod
    def load(cls, path):
        with os.fdopen(os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)) as stream:
            raw = stream.read(4097)
        require(len(raw) <= 4096, 'Oversized handoff receipt.')
        return cls(**json.loads(raw))


def server_addresses(server):
    net = server['public_net']
    ipv6 = ipaddress.IPv6Network(net['ipv6']['ip'])
    return str(ipaddress.IPv4Address(net['ipv4']['ip'])), str(ipv6.network_address + 1)


@dataclass(frozen=True)
class Observation:
    attached: int | None
    routes: tuple


class HetznerHandoff:
    def __init__(self, cloud, proof):
        require(cloud.scope == proof.scope, 'Handoff receipt belongs to a different rehearsal.')
        self.cloud = cloud
        self.proof = proof

    def resource(self, collection, identity, name):
        resource = self.cloud.call('GET', f'{collection}/{identity}')[collection[:-1]]
        require(resource['id'] == identity and resource['name'] == name and
                resource['labels'].get('rehearsal') == self.proof.scope, 'Unexpected Hetzner resource identity.')
        return resource

    def rrset(self, record_type):
        return f'zones/{self.proof.zone}/rrsets/@/{record_type}'

    def settled(self):
        for kind in ('servers', 'volumes', 'zones'):
            result = self.cloud.call('GET', f'{kind}/actions?status=running&per_page=1')
            require(result['actions'] == [] and not result.get('meta', {}).get('pagination', {}).get('next_page'),
                    'Hetzner has an unsettled action; no mutation was attempted.')

    def observe(self):
        proof = self.proof
        self.settled()
        for part, identity, expected in (('old', proof.old, proof.old_addresses),
                                         ('new', proof.candidate, proof.candidate_addresses)):
            host = self.resource('servers', identity, f'{proof.scope}-{part}')
            require(server_addresses(host) == addresses(expected), 'A host address changed during the handoff.')
            if part == 'new':
                require(host.get('image', {}).get('id') == proof.image and host['status'] == 'running',
                        'The candidate is not running the qualified image.')
        volume = self.resource('volumes', proof.volume, f'{proof.scope}-publication')
        zone = self.resource('zones', proof.zone, rehearsal_zone(proof.scope))
        require(zone['mode'] == 'primary', 'Expected a primary rehearsal zone.')
        routes = []
        for record_type in RECORD_TYPES:
            rrset = self.cloud.call('GET', self.rrset(record_type))['rrset']
            require(rrset['name'] == '@' and rrset['type'] == record_type and len(rrset['records']) == 1,
                    'Unexpected rehearsal apex record set.')
            routes.append(str(ipaddress.ip_address(rrset['records'][0]['value'])))
        self.settled()
        return Observation(volume['server'], tuple(routes))

    def advance(self, verify_fenced, verify_candidate, verify_routed, *, allowed=None):
        """Make at most one provider mutation, or verify the observed handoff."""
        proof = self.proof
        old, new = addresses(proof.old_addresses), addresses(proof.candidate_addresses)
        current = self.observe()
        verify_fenced()
        if current == Observation(proof.old, old):
            path, payload, outcome = f'volumes/{proof.volume}/actions/detach', {}, 'detached'
            expected = Observation(None, old)
        elif current == Observation(None, old):
            path, outcome = f'volumes/{proof.volume}/actions/attach', 'attached'
            payload = {'server': proof.candidate, 'automount': False}
            expected = Observation(proof.candidate, old)
        elif current.attached == proof.candidate and current.routes in (old, (new[0], old[1]), new):
            if current.routes == new:
                require(allowed is None or 'complete' in allowed, 'Observed handoff is already complete.')
                verify_candidate(dict(zip(DIGEST_KEYS, proof.digests)))
                verify_routed(new)
                require(self.observe() == current, 'Handoff changed during final verification.')
                return 'complete'
            index = 0 if current.routes == old else 1
            record_type = RECORD_TYPES[index]
            path, outcome = f'{self.rrset(record_type)}/actions/set_records', f'routed-{record_type}'
            payload = {'records': [{'value': new[index]}]}
            expected = Observation(proof.candidate, (new[0], old[1]) if index == 0 else new)
        else:
            raise HandoffError('Live volume and DNS do not match a safe handoff step.')

        require(allowed is None or outcome in allowed, 'Observed state is outside the requested rehearsal steps.')
        if outcome.startswith('routed-'):
            verify_candidate(dict(zip(DIGEST_KEYS, proof.digests)))
        require(self.observe() == current, 'Handoff changed before the mutation.')
        result = self.cloud.call('POST', path, payload)
        self.cloud.wait_action(result['action'])
        require(self.observe() == expected, 'Hetzner did not confirm the requested handoff change.')
        return outcome
