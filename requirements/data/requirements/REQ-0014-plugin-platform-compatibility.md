---
id: REQ-0014
type: requirement
title: Develop cross-platform plugins or explicitly restrict their platforms
status: approved
priority: must
area: Integrations
goals: [GOAL-0001]
acceptanceCriteria:
  - id: AC-01
    text: "Users can tell whether a plugin is usable on all Situate platforms or only on an explicitly named subset."
    status: open
  - id: AC-02
    text: "A plugin designated as cross-platform can perform its intended functions on supported desktop and mobile platforms."
    status: open
  - id: AC-03
    text: "For a deliberately restricted plugin, the platform limitation and its reason are apparent."
    status: open
  - id: AC-04
    text: "After synchronization to an unsupported platform, a plugin is not presented as fully usable there."
    status: open
  - id: AC-05
    text: "A plugin with mixed platform support can expose supported functions and views while identifying unavailable ones and their reasons."
    status: open
  - id: AC-06
    text: "Workspace-wide development and reusable connections are implemented and qualified on macOS; synchronized source or portable JavaScript alone is not presented as iOS support."
    milestone: Workspace-wide development with reusable connections
    status: implemented
  - id: AC-07
    text: "A consumer's effective availability reflects required connection functions: a portable view is not presented as usable when its required connection function is unavailable."
    milestone: Workspace-wide development with reusable connections
    status: implemented
  - id: AC-08
    text: "Availability distinguishes unsupported platform, missing implementation, missing permission or account access, and a failed operation; installed or checked connection code alone is not reported as usable access."
    milestone: Workspace-wide development with reusable connections
    status: implemented
  - id: AC-09
    text: "Consumers use declared connection functions rather than depending on native implementation details; platform limitations and their reasons remain visible."
    milestone: Workspace-wide development with reusable connections
    status: implemented
  - id: AC-10
    text: "Users can set up several plugins in one development conversation, whether a local prerequisite is missing or the code needs to support another platform. Deferring setup starts no conversation."
    status: in-progress
  - id: AC-11
    text: "Two devices on the same platform can use different local settings for one plugin. A changed setup version requires verification again; a code change alone does not."
    status: in-progress
  - id: AC-12
    text: "Users can opt into automatic activation of compatible new plugins on this device. A local disable, an outstanding setup, an unavailable dependency or recovery mode prevents automatic activation."
    status: in-progress
---

## Description

The first plugin-development milestone, [Plugin Launchpad](REQ-0033-stage-and-activate-plugin-changes.md#first-iteration-plugin-launchpad), originally covered development and plugin use on macOS only. [REQ-0012](REQ-0012-platform-availability.md) also requires these workflows on Windows. The original macOS checks do not qualify other platforms.

Plugins developed for Situate must either be usable on all supported platforms or be explicitly restricted to specific platforms. A restriction is necessary, for example, when a plugin uses system functions unavailable on other platforms.

Cross-platform consistency is the default; restrictions must reflect unavailable platform capabilities rather than an intentionally reduced mobile feature set. Plugins declare availability at the function and view level, so a plugin may expose only the parts supported on a particular device.

Supported platforms and deliberate restrictions must be apparent. Creating and synchronizing a plugin must not suggest cross-platform usability that does not actually exist.

The initial qualification criteria for workspace-wide development with reusable connections also applied to macOS only. Later function- and view-level portability remains approved, with effective availability constrained by required dependencies. The native access route and permissions for each concrete connection require verification; no Apple API, iOS equivalent or distribution eligibility is assumed.

### Device setup

Two Macs can have different software installed. Plugins that require a local program, mount or hardware device declare what to check and version those requirements separately from the code. The resulting settings belong to the local workspace installation. A path discovered on one computer must not replace the path on another.

After synchronization, users can select plugins to use on this device and optionally trust future compatible additions. [Local activation](REQ-0032-manage-plugin-status-and-disabling.md#plugin-management-and-recovery) still requires a suitable source revision. Users can defer setup and return to it from Plugins. When a plugin needs work, one action starts a development conversation for the selection. The agent can check prerequisites, configure this device or adapt the shared code while preserving support for other devices. If the plugin cannot run here, it stays inactive here. An app update requirement remains distinct.

## Rationale

Individually created tools should fit Situate's cross-device use. Where technical system boundaries prevent this, users need clear limitations rather than an unexpectedly nonfunctional plugin.

## Source

Private requirements elicitation conversation; date not recorded, transcript not included. Topics: explicitly cross-platform plugin development or deliberate restrictions due to platform-specific system functions; confirmation as a must-have requirement.

Private architecture strategy clarification, 2026-09-29; transcript not included. Maximum practical cross-platform consistency and explicit function- and view-level availability were confirmed.

Private workspace-development platform clarification; date not recorded, not publicly available. macOS-only connection qualification, dependency-derived availability and distinct implementation/access/platform failures were selected; native APIs and iOS qualification remain unresolved.

## Open questions

- How is stated platform compatibility checked before use?
- How are partially available functions and views labeled without suggesting full plugin compatibility?
