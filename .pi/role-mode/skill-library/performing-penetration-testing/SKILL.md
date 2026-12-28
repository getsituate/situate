---
name: performing-penetration-testing
description: Review public endpoints or trust boundaries in Situate code and deployment settings, or assess evidence from an authorized penetration test.
license: MIT
metadata:
  author: Jeremy Longshore <jeremy@intentsolutions.io>
---

# Security boundary review

## Authorization and scope

Confirm the exact target, ownership, allowed techniques, environment, and data-handling limits before active testing. A request to review configuration is not permission to scan a public service or exploit a vulnerability. Prefer local synthetic fixtures and read-only configuration review when they answer the question.

Do not install scanners, contact external targets, submit private code to third parties, brute-force credentials, or perform destructive tests without explicit approval. Stop when a finding crosses the agreed boundary.

## Check the boundary

State which actor may access which resource and where the application or deployment must enforce that rule. Compare the affected code, deployment settings and existing checks. A repository default does not establish what is deployed.

Prefer the smallest read-only check or local regression test that answers the question. Use synthetic data only. Keep credentials, personal workspaces, customer data and production logs out of fixtures and reports. Remove only temporary resources you created and retain requested evidence.

## Report findings

Separate confirmed failures from open questions. For each finding, give the affected assets and version or configuration, preconditions, reproducible evidence, demonstrated impact, proposed correction and a regression check. Redact secrets and identifying details, including in supplied reports. Use OWASP, CWE or CVE identifiers only when supported by the evidence.

Name missing prerequisites, incomplete checks and uncertain external effects. A limited review cannot certify compliance or rule out other vulnerabilities.

For CVSS scoring, the optional [calculator instructions](scripts/README.md) cover the bundled helper. It requires the external `cvss` Python package; do not install it automatically. A score complements evidence and does not establish exploitability.

## Sources and licensing

See [sources and licensing](SOURCES.md) for the upstream skill attribution and retained MIT notice.
