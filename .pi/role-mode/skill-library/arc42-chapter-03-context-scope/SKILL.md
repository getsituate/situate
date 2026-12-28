---
name: arc42-chapter-03-context-scope
description: Document Situate’s external actors, system boundary and business or technical exchanges in arc42 chapter 3. Use chapter 5 for internal decomposition.
---

# Context and scope

Start with agreed scope and exclusions in the catalog and foundations. Treat Situate as one black box. Who operates a service and whether it belongs inside that box are separate questions. Explain the boundary for managed infrastructure.

In `docs/architecture/03-context-scope/`, keep the views distinct:

- **Business context (CEO):** Show every known external communication partner, including user roles and neighboring systems. Label directional arrows with what enters or leaves. Explain responsibilities, business processes and critical dependencies, including indirect ones that affect the exchange. Distinguish indirect dependencies from direct interfaces.
- **Technical context (CTO):** Where integration details affect design, map each exchange to its channels, protocols, formats, authentication, trust boundaries and applicable hardware or network connections. Show who controls each side. Include relevant quality requirements and failure handling without guessing guarantees.

Use a context diagram for the business view and a separate technical diagram when needed. Add a short interface table for complex exchanges. Follow the [diagram workflow](../../../../docs/architecture/README.md#update-diagrams) for source and SVG changes.

Trace each direction across both views and compare names and boundaries with the catalog and chapters 5–7. Mark unknown interfaces or details as open questions; do not add speculative integrations. Exclude credentials, secret endpoints and private infrastructure details.
