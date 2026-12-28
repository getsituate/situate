---
name: capturing-user-guide-screenshots
description: Select, capture or verify native Situate app images for website pages and user guides. Excludes rendered web pages and visual regression baselines.
---

# Capture native Situate screenshots

For macOS, match the signed release, language and state the page describes. Keep candidate images with the draft until release. A workshop scene or browser baseline cannot stand in for the native app. A prepared result illustrates a state; it does not prove that a model or provider produced it.

For macOS captures, use the [test VM](../../../../docs/development/testing.md#native-tests-in-a-macos-vm) unless the user explicitly authorizes the host desktop. Use a disposable profile and synthetic workspace. Do not use personal data, real accounts or stored credentials. A separate home directory does not isolate the keychain.

## Capture

For missing guide images, capture the states readers need to recognize a control or outcome. Respect text-only and review-only requests. If the VM is unavailable, report the blocker rather than switching to the host.

For a single shot, run the [native capture command](../../../../client/README.md#visual-review-and-screenshots) from `client/` in the same desktop session as the isolated app. Target its PID, not the first matching process. Use a fresh output path. `--launch` creates a development build, not a release capture.

```sh
npm run screenshot:native -- --pid "$app_pid" --output test-results/guide-captures/files-open.png
```

For automated captures, use the [host runner](../../../../tools/guide-research-capture.mjs) and [guest journey](../../../../client/scripts/guide-research-guest.mjs) as examples. They target a specific release and scenario.

- Set `SITUATE_NATIVE_EXECUTOR=vm` on the host. Stage only the matching app, fixtures and required scripts. Verify the signature, identifier and version before launch.
- In the guest, check that Situate is closed before [staging the disposable profile](../../../../client/scripts/guide-capture-profile.mjs). Write PNGs under the run’s `artifacts/` directory. Stop the owned app before restoring the profile.
- After `execute()` completes, use [`readArtifact("name.png")`](../../../../tools/native-vm.mjs) with the filename alone (8 MiB maximum per file). Save the originals in `client/test-results/` before cleanup. If completion or profile restoration is uncertain, retain the run for recovery.

## Review

Inspect each image at its intended size for private details, clipped labels, stray overlays and unreadable text. Reuse an existing capture only if it matches the state and version. Keep the version, language, window size and state with the original PNG.

- **Website:** Follow [App screenshots](../../../../website/README.md#app-screenshots) for WebP conversion and the capture manifest. If the important detail disappears on a phone, try a tighter crop or a narrower native window. Keep the full window available in the viewer.
- **Guide:** Include only reviewed images in the article’s asset directory. Follow the [guide conventions](../../../../docs/user-manual/README.md).

Use meaningful alt text and keep the explanation usable without the image. Report missing states and blockers rather than substituting placeholders.
