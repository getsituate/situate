---
id: REQ-0012
type: requirement
title: Provide Situate on desktop and mobile platforms
status: approved
priority: must
area: Platforms and synchronization
goals: [GOAL-0001]
---

## Description

The long-term platform goal is availability on Windows, Linux, macOS, Android and iOS. Personal organization should not be tied to a single operating system. This requirement does not prescribe a technical implementation.

The website offers public downloads for macOS and Windows 10 version 22H2 or later (x64 and ARM64). Both desktop apps support direct updates. The iOS 26+ beta is available through internal TestFlight. This does not imply a public App Store release or feature parity with the desktop apps. Linux desktop and Android remain deferred. See the [platform scope](../foundations.md#mvp-platform-scope).

Windows must support every product feature available on macOS, including features that currently require particular Mac hardware, such as dictation. Windows may use different platform mechanisms, but it must preserve the user-visible workflows and guarantees. Features must not be omitted to qualify an initial Windows release. Platform restrictions of individual plugins are governed by [REQ-0014](REQ-0014-plugin-platform-compatibility.md).

Starting with the first stable Windows release, the desktop release pipeline builds macOS and Windows from the same source revision and reserved version. It publishes the macOS packages and both Windows installers in one GitHub Release and enables direct updates for both Windows architectures. Initial Windows installers may omit Authenticode signing. The website may offer these installers after disclosing the lack of signing and requiring confirmation before starting the download. Update packages require a version-bound updater signature regardless of Authenticode signing. CI builds and tests Windows; the release pipeline builds, qualifies and publishes the Windows artifacts. Direct installations on both desktop platforms use the [app update mechanism](REQ-0068-update-direct-desktop-installations.md). Desktop app-store distribution is optional; [package-manager support](REQ-0071-support-desktop-package-managers.md) is a separate should-have requirement. Public mobile distribution must use app stores. The iOS beta uses TestFlight and Apple-managed updates. Direct Linux installation remains deferred.

The desktop and mobile platforms retain the goal of equivalent functional scope, including local agent-driven plugin creation, modification and testing. Mobile is not intended as a read-only or consumption-only companion. No implementation from the previous prototype is to be carried forward; technology selection remains open within the [foundations](../foundations.md).

The interface should use a common responsive design and component system rather than separately styled native interfaces. Usability on less powerful devices is an explicit design concern; no device baseline or quantitative performance target has been selected.

## Rationale

Users should be able to use Situate on common desktop and mobile operating systems rather than adapt their device choices to a single supported system.

## Source

Private requirements elicitation conversation; date not recorded, transcript not included. Topics: explicit listing of Windows, Linux, Mac, Android and iOS; subsequent confirmation of all listed platform, synchronization and plugin requirements as must-have requirements.

Private architecture-constraints clarification conversation; date not recorded, transcript not included. Mandatory mobile app-store distribution and optional desktop app-store distribution were confirmed.

Private architecture strategy clarification, 2026-09-29; transcript not included. Equivalent desktop/mobile scope, a uniform responsive interface and attention to less powerful devices were confirmed. Flutter and Rust or Go were identified as candidates, not selected technologies.

Private application-update and compatibility clarification; date not recorded, transcript not publicly available. Direct desktop installation, including a website-provided macOS DMG and Windows installer, was confirmed as must-have. Package-manager support was classified separately as should-have.

MVP platform prioritization, 2026-11-13. The initial release targeted macOS with a website DMG and direct updates.

Subsequent platform decisions required Windows feature parity, native CI verification and direct distribution. The [desktop release v2026.12.28](https://github.com/getsituate/situate/releases/tag/v2026.12.28) includes both Windows installers and the universal macOS package. iOS is supported through internal TestFlight. Public App Store release, Linux desktop and Android have no committed delivery dates.

## Acceptance criteria

### macOS

- Situate can be launched and used on macOS without another operating system.
- Users can request local plugin creation, modification and testing on macOS, subject to explicitly identified capability limits.
- Shared views and components adapt to macOS window sizes while retaining common styling and interaction conventions.
- Supported macOS versions can be identified for usability verification.
- Users can download a macOS DMG from Situate's website and install and update the application without an app store.

### Windows

- A supported Windows installation can run every feature available on macOS, including local agent-driven plugin creation, modification and testing. Native verification covers the Windows-specific paths for these features.
- GitHub Releases offers stable installers for x64 and ARM64 and provides their SHA-256 checksums in a downloadable `SHA256SUMS.txt` asset, not in the release notes.
- The desktop release pipeline builds both Windows installers for the reserved macOS release version and verifies their version-bound updater signatures. For Windows release qualification, it runs the native host and core tests and exercises the exact ARM64 installer on the GitHub-hosted Windows 11 ARM64 runner. Successful Windows and macOS checks allow the shared GitHub Release to publish automatically. The Windows update feed serves the matching installer and signature for each architecture independently of the website download link.
- The website serves the same installer bytes published on GitHub Releases for both Windows architectures from the same origin as the macOS download. When the browser reliably identifies a matching architecture, that installer is emphasized; both remain selectable. Before downloading an unsigned installer, the user sees that the Windows app is fully supported, signing will follow in a later release, and Windows may warn or block installation. The download starts only after confirmation.
- Windows 10, version 22H2, is the minimum Windows version for the first release on x64 and ARM64. Document the supported versions and architectures separately from the release test coverage. Native x64 and Windows 10 release qualification, WebView2 bootstrap, and physical-device checks do not block GitHub publication. Complete physical-device checks before enabling the website download link.

### iOS TestFlight beta

- Eligible internal testers can install and update the signed iOS beta through TestFlight. The beta requires iOS 26 or later.
- Verify affected iOS workflows in the native client. Record simulator, physical-device and signed-build evidence separately; browser checks and distribution alone do not qualify a workflow.
- Preserve workspace data and public plugin interfaces under the applicable compatibility policies. Do not treat TestFlight workspaces as disposable.

### Deferred platform and distribution criteria

These remain longer-term goals, not current release gates.

- Provide usable applications on Linux desktop and Android after explicit platform activation and native qualification.
- Retain equivalent desktop/mobile plugin creation, modification and testing without requiring another device for those workflows.
- Adapt shared views to mobile sizes and identify supported versions and device classes.
- Distribute public mobile releases through app stores and retain the direct Linux installation goal.

## Open questions

- Which native environments can extend Windows qualification beyond hosted Windows 11 ARM64?
- What native qualification and device coverage are needed for a public iOS App Store release?
- When should Linux desktop or Android enter active scope?
- Which other operating system versions, Linux distributions and device classes are supported?
- Which platform capabilities limit otherwise equivalent functionality, particularly local plugin execution and testing under mobile store rules?
- Which representative lower-powered devices and performance targets should guide acceptance testing?
- Which additional mobile app stores and desktop distribution channels are supported?
- Which direct Linux installation formats are supported?
