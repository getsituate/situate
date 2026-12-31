"""Change application membership without moving either production volume."""

import time


class Refused(RuntimeError):
    pass


def require(condition, message):
    if not condition:
        raise Refused(message)


def wait_healthy(balancer, old, new, *, timeout=120):
    deadline = time.monotonic() + timeout
    while True:
        if balancer.check({old, new}, {old, new}):
            return
        require(balancer.check({old, new}, {old}), "Serving target lost health during admission.")
        if time.monotonic() >= deadline:
            # Only compensate for a confirmed, unhealthy addition. An API error
            # is not evidence that the mutation did or did not happen.
            balancer.remove(new, old)
            raise Refused("Candidate failed health checks and was withdrawn.")
        time.sleep(2)


def switch(balancer, hosts, old, new, previous, candidate):
    """Both stacks are running. Never withdraw the last verified target."""
    require(old != new, "Application hosts must differ.")
    hosts.probe(old, previous)
    hosts.probe(new, candidate)
    hosts.public()
    balancer.add(new, old)
    wait_healthy(balancer, old, new)
    try:
        hosts.probe(new, candidate)
        hosts.public()
    except Refused:
        hosts.probe(old, previous)
        balancer.remove(new, old)
        require(balancer.check({old}, {old}), "Candidate withdrawal is unconfirmed.")
        hosts.public()
        hosts.drain(new)
        raise
    balancer.remove(old, new)
    require(balancer.check({new}, {new}), "Replacement is not the sole healthy target.")
    try:
        hosts.public()
        hosts.probe(new, candidate)
    except Refused:
        # A failed observation is reversible while both stacks are intact.
        # Do not retry an uncertain provider write, drain or publication.
        hosts.probe(old, previous)
        balancer.add(old, new)
        wait_healthy(balancer, new, old)
        balancer.remove(new, old)
        require(balancer.check({old}, {old}), "Return to the previous target is unconfirmed.")
        hosts.public()
        hosts.drain(new)
        raise Refused("Post-cutover probe failed. Previous target restored; reconcile the deployment.") from None
    hosts.drain(old)
    require(balancer.check({new}, {new}), "Target changed while draining.")
    hosts.probe(new, candidate)
    hosts.public()
