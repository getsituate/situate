---
name: arc42-chapter-07-deployment-view
description: Map software, storage, configuration and trust boundaries to deployment nodes and environments in arc42 chapter 7. Use for topology documentation, not setup or deployment execution.
---

# Deployment view

The CTO owns deployment and operations. Verify implemented placements against build and deployment assets. Distinguish actual, proposed and unavailable environments. Do not assume servers, containers or a cloud provider.

In `docs/architecture/07-deployment-view/`, make it possible to trace a chapter 5 block to its artifact, execution node and persistent storage in each relevant environment. Include devices and local storage where applicable. Show shared nodes, replicated artifacts, network paths, trust boundaries, operational control and relevant geographic or environment differences.

Keep developer tooling and CI separate from product runtime. A Linux build host, for example, does not establish Linux desktop support. Check distribution scope against REQ-0012.

- **Configuration:** Identify sources, setting names, purposes, required versus optional settings, safe defaults and overrides. Never include credentials, secret values or private infrastructure details. Link reusable deployment definitions rather than copying them.
- **Operations:** Cover applicable installation, delivery, updates, persistence, scaling, failover, observability and recovery. Separate configured backups from demonstrated restoration. Mark untested recovery assumptions and link risks to chapter 11 and significant choices to chapter 9.

Use the following resources for structure, not as evidence of actual environments.

## Resources

- Read [deployment patterns](references/deployment-patterns.md) when comparing runtime placements; select only applicable patterns.
- Use the [review checklist](references/checklist.md) for relevant environments and boundaries.
- Adapt the [chapter template](assets/template.md) to AsciiDoc without inventing environments.
