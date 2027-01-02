"""Change application membership without moving either production volume."""

import time


class Refused(RuntimeError):
    pass


def require(condition, message):
    if not condition:
        raise Refused(message)


def wait_healthy(balancer, old, new, *, restoring=False, timeout=120):
    deadline = time.monotonic() + timeout
    while True:
        if balancer.check({old, new}, {new} if restoring else {old, new}):
            return
        if not restoring and not balancer.check({old, new}, {old}):
            raise RuntimeError("Serving target lost health during admission.")
        if time.monotonic() >= deadline:
            raise Refused("Target failed health checks.")
        time.sleep(2)


def withdraw(balancer, hosts, old, new):
    hosts.assert_fenced()
    balancer.remove(new, old)
    require(balancer.check({old}, {old}), "Candidate withdrawal is unconfirmed.")
    hosts.public()
    hosts.drain(new)


def switch(balancer, hosts, old, new, previous, candidate):
    """Both stacks are running. Never withdraw the last verified target."""
    require(old != new, "Application hosts must differ.")
    hosts.probe(old, previous)
    hosts.probe(new, candidate)
    hosts.public()
    with hosts.downloads() as finish:
        hosts.assert_fenced()
        balancer.add(new, old)
        try:
            wait_healthy(balancer, old, new)
            hosts.probe(new, candidate)
            hosts.public()
        except Refused:
            hosts.probe(old, previous)
            withdraw(balancer, hosts, old, new)
            raise
        hosts.assert_fenced()
        balancer.remove(old, new)
        try:
            require(balancer.check({new}, {new}), "Replacement is not the sole healthy target.")
            finish('withdrawn', timeout=300)
            hosts.public()
            hosts.probe(new, candidate)
            require(balancer.check({new}, {new}), "Replacement lost health before drain.")
        except Refused:
            # Compensate only for failed probes after confirmed target removal.
            hosts.probe(old, previous)
            hosts.assert_fenced()
            balancer.restore(old, new)
            wait_healthy(balancer, new, old, restoring=True)
            withdraw(balancer, hosts, old, new)
            raise Refused("Post-cutover probe failed. Previous target restored; reconcile the deployment.") from None
        # Once the edge has received TERM, a failed transfer requires reconciliation,
        # not automatic readmission of a partially stopped stack.
        hosts.drain(old, finish)
    require(balancer.check({new}, {new}), "Target changed while draining.")
    hosts.probe(new, candidate)
    hosts.public()
