---
name: make-a-prototype
description: Build an interactive prototype to test navigation, feedback or recovery when a static sketch cannot answer the question.
---

# Make a prototype

Agree on the question, scenario, entry state and observable outcome. Choose the lowest fidelity that can answer it. A clickable storyboard is enough for navigation questions; editing, feedback or recovery questions may need working state.

For Situate, use the independent [Vue design workshop](../../../../docs/development/design-workshop.md) under `client/workshop/src/`. Extend an existing scenario for another state of the same interaction. Use workshop-local Vue components, styles and brand snapshot. No live product imports, standalone HTML replicas or automatic synchronization. Keep fixtures, simulated services and proposal notes separate from production services and the requirements catalog. Copy selected designs into production only with explicit implementation approval.

Inspect existing tooling and components before introducing dependencies. Respect approved technology constraints for implementation-like prototypes; explicitly distinguish a disposable sketch from production architecture. Do not turn a prototype request into application implementation.

Use synthetic content and local fixtures. Do not connect real accounts, send messages, charge money or run live AI merely to demonstrate a flow. Identify simulated effects in the surrounding prototype notes; do not present them as implemented capabilities.

Implement the tested path and the relevant alternate or failure path. Keep state and feedback coherent:

- Controls required by the task work and have understandable labels.
- Back, cancel and retry behave consistently within the chosen scope.
- Pending, completed and uncertain outcomes are distinguishable where applicable.
- Keyboard focus and touch behavior suit the intended device.
- Out-of-scope controls do not falsely imply working effects.

Add persistence, animation and simulated latency only if the test needs them. Do not require a design system or high-fidelity visuals for an early flow test.

Run through the scenario in the rendered artifact, including its important interruption. Check console errors and relevant automated tests when available. State exactly what was exercised, what is simulated and what could not be verified. Code inspection alone is not proof of rendered behavior.

Report the test question, working scope, limitations and next decision. For workshop changes, give the visible scenario and starting state names and the actions needed to reach the changed view.
