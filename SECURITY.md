# Security policy

## Report a vulnerability

Report suspected security vulnerabilities through [GitHub private vulnerability reporting](https://github.com/getsituate/situate/security/advisories/new). Reports are not public. If you cannot use GitHub, email [marcus.held@getsituate.com](mailto:marcus.held@getsituate.com).

Marcus Held handles security reports. Do not disclose vulnerability details in public issues, pull requests or discussions.

Include what you can:

- The affected app version, operating system and distribution channel (macOS or Windows direct download, or iOS TestFlight).
- The potential security impact and any prerequisites for exploiting the issue.
- Reproduction steps or a minimal proof of concept, preferably using synthetic data.

Do not include credentials, private workspaces or other personal data. You do not need a complete exploit to report a suspected vulnerability.

Use [GitHub issues](https://github.com/getsituate/situate/issues) for ordinary bugs without a security impact. If you are unsure whether an issue affects security, report it privately first.

## Exposed credentials

If credentials are exposed, revoke or rotate them immediately if you control them. Otherwise, notify their owner through a confidential channel. Report exposures affecting Situate through the private channels above, identifying the location without copying the secret value. Deleting an exposed value from a file does not remove it from Git history or invalidate it.

## Versions receiving security fixes

We accept security reports for the public macOS and Windows releases and for the internal iOS TestFlight beta.

Security fixes are delivered in the latest release for the affected desktop platform or a new iOS TestFlight build. We do not promise backports to older versions. Linux desktop and Android remain deferred.

## Response and disclosure

We do not guarantee response or resolution times. We will coordinate publication of vulnerability details with the reporter, considering the issue's impact and the availability of a fix. Please keep details private while we assess the report and agree on disclosure.
