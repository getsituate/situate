"""Select the serving digest and promote only the qualified replacement."""

import hashlib
import json
import os
import sys

from hetzner import Balancer
from hosts import Hosts, PYTHON, pf, target
from rollout import require, switch
import deploy


def observe(hosts, balancer):
    hosts.verify(balancer)
    active = balancer.current(hosts.slots)
    hosts.check_origin()
    store = hosts.database()
    image = hosts.installed(active)
    hosts.probe(active, image)
    hosts.public()
    evidence = json.dumps([active, image, store, hosts.config], sort_keys=True).encode()
    return active, image, store, hashlib.sha256(evidence).hexdigest()


def promote(hosts, balancer, selected, review, reload_origin):
    active, previous, store, binding = observe(hosts, balancer)
    require(binding == selected, 'Serving host, source image or store changed after selection.')
    if review:
        require(pf.observed_format(store, 'running store') == pf.observed_format(review['qualification'], 'candidate'),
                'Candidate requires a different database format.')
    require(review or reload_origin, 'No change to promote.')
    if reload_origin:
        hosts.reload()
        hosts.public()
    if not review:
        return
    candidate, = hosts.slots - {active}
    require(balancer.check({active}, {active}), 'Unexpected membership before staging.')
    hosts.stage(candidate, review)
    hosts.verify(balancer)
    require(hosts.database() == store, 'Store identity changed while staging.')
    switch(balancer, hosts, active, candidate, previous, review['image_ref'])


def main(action, env):
    require(action in ('plan', 'promote') and env['HOSTING_TOPOLOGY'] == 'blue-green'
            and env['BACKEND_ACTION'] == 'rollout', 'Invalid deployment operation.')
    config = target(env['BLUE_GREEN_TARGET'])
    require(str(config['backend_volume']) == env['BACKEND_VOLUME_ID'], 'Backend volume changed.')
    balancer = Balancer(env['HCLOUD_TOKEN'], config['balancer'], config['network'])
    hosts = Hosts(config, env['HOSTING_OPERATOR_KEY'])
    if action == 'plan':
        _, image, _, binding = observe(hosts, balancer)
        print(json.dumps({'image': image, 'binding': binding}))
        return
    review = None
    if env['REPLACE_APP'] == 'true':
        review, _, _ = deploy.verified_image(env)
    deploy.main_only('hosting-production')
    branch = deploy.api('branches/main')
    require(branch['protected'] is True and branch['commit']['sha'] == env['GITHUB_SHA']
            and pf.matches(env['GITHUB_SHA'], pf.SOURCE_SHA), 'Expected the latest protected main.')
    with hosts.fence():
        print('locked', flush=True)
        require(sys.stdin.readline() == 'promote\n', 'Missing deployment confirmation.')
        hosts.assert_fenced()
        promote(hosts, balancer, env['SELECTED_BINDING'], review, env['RELOAD_ORIGIN'] == 'true')
        require(hosts.publication() == hosts.evidence, 'Publication changed during promotion.')
        record(hosts, env['GITHUB_SHA'])
    print('complete', flush=True)


def record(hosts, revision):
    # Release publishers check this only in conjunction with the successful operation.
    script = """from pathlib import Path
import sys
path = Path('/usr/local/lib/situate/blue-green-revision')
pending = path.with_suffix('.next')
with pending.open('x') as out:
    out.write('source_revision=' + sys.argv[1] + '\\n')
pending.chmod(0o644)
pending.replace(path)"""
    hosts.assert_fenced()
    hosts.remote(hosts.state, *PYTHON, '-c', script, revision)


if __name__ == '__main__':
    try:
        main(sys.argv[1], os.environ)
    except (RuntimeError, pf.Refusal) as error:
        sys.exit(str(error))
    except (KeyError, TypeError, IndexError, ValueError, OSError):
        sys.exit('Cannot verify blue-green delivery. Check the protected inputs and live state.')
