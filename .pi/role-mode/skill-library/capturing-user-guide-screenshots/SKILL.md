---
name: capturing-user-guide-screenshots
description: Capture native Situate screenshots for website pages and end-user guides from the matching macOS release or candidate build. Use for selecting, taking, and reviewing product images with the existing window capture and VM workflows.
---

# Capture native Situate screenshots

## Choose the app and the shot

Use the signed macOS release the article describes. For an unpublished feature, use the matching candidate build and keep its images with the draft. Check the app version and interface language before taking the first image. Workshop scenes, browser captures, and visual regression baselines do not represent the released macOS app.

List the few states the article needs to show, then try to capture them during the task using the workflow below. A list of proposed shots is not a substitute for PNG files. Use one app session for the series, with a consistent window size and appearance. Use a fresh app profile and an isolated workspace with synthetic names and files. Do not open an existing personal profile, connect real accounts, or capture private paths, notifications, or credentials. Save initial PNGs in an ignored directory under `client/test-results/`.

When an image needs to show a reproducible state, prepare a workspace with realistic fictional content and open it in the matching native app. An example plugin list or reply draft shown in a chat does not require a live model call. Label variable results as examples so readers know their own output may differ. If the image is meant to show that an action succeeded, verify the action separately; a prepared state alone does not establish that the model or provider produced it.

## Take the image

Use the [macOS test VM](../../../../docs/development/testing.md#native-tests-in-a-macos-vm) by default. The [native capture command](../../../../client/README.md#visual-review-and-screenshots) captures one visible window on the Mac where it runs. It does not connect to a guest, launch the released app, or navigate it for you. Do not switch to the host desktop without explicit authorization if the VM is unavailable.

**One-off capture:** In an available guest desktop with the matching app and capture scripts, navigate to the state manually, then run the command from `client/` in that same desktop session. Use the PID of the isolated instance you prepared, not the first process with a matching name. If needed, ask the user to prepare the state in the guest. With explicit host authorization, the same command works on the host against an isolated instance.

```sh
npm run screenshot:native -- --pid "$app_pid" --output test-results/guide-captures/files-open.png
```

Use a new output path for each take. Keep only the target window visible. If macOS denies capture, check Screen Recording permission for the guest process that takes the shot. `--launch` builds an isolated development variant; it is not a shortcut to screenshots of a published release.

**Repeated states or a guest without a checkout:** Use a temporary script with the existing [native VM transport](../../../../tools/native-vm.mjs), [accessibility actions](../../../../client/scripts/qualification-accessibility.mjs), and [window capture](../../../../client/scripts/screenshot-native.mjs). No full checkout or npm install is needed in the guest:

1. On the host, set `SITUATE_NATIVE_EXECUTOR=vm`. Use `createNativeVmRun()` to stage and execute an entry point under the guest desktop queue. Transfer only the app artifact, synthetic fixture, and needed scripts. The [official macOS update feed](https://getsituate.com/releases/current/update.json) identifies the current release archive; use the exact version the article targets. Stage the `.app.tar.gz` as a single file, unpack it in the guest, and verify the bundle's Developer ID signature, identifier, and version before launch.
2. Launch the app from the owned guest run directory with disposable app data. For the signed app, use a fresh guest profile or launch the bundle executable with `HOME` and `CFFIXED_USER_HOME` pointed at a private directory owned by the run. Check that Foundation resolves the home and application-support paths there before launching. A home override does not isolate the guest keychain; do not use stored credentials.
3. Target the process you launched. Navigate by accessible role and name, wait for the expected control or content, then call `captureScreenshot({ root: guestClient, pid: String(appPid), output })` in the guest. `guestClient` is the staged `client/` directory. Stage `screenshot-native.mjs`, `native-smoke-runtime.mjs`, `native-desktop-session.mjs`, and `window-info.swift` in `client/scripts/`, and `run-coordinated.mjs` in `tools/`. For navigation also stage `qualification-accessibility.mjs` and, if using native text assertions, `qualification-ax-text.swift` in `client/scripts/`.
4. Return the PNGs to the ignored host directory before guest cleanup. The transport has no download method; a temporary host wrapper can capture guest stdout privately and decode named base64 PNG records directly to files without printing the records. Clean up the owned guest run after execution completes. If execution status is uncertain, follow the VM recovery guidance instead of deleting its files or locks.

## Review each capture

Open every image. Confirm the language, visible window, and state against the article. Look for clipped labels, tooltips, stray focus rings, and overlays. If a keyboard-focus tooltip remains after moving the pointer, dismiss it in that state with Escape and check that the intended view is still visible before recapturing. Do not dismiss dialogs or change focus if they are what the image is meant to show.

Keep the original PNGs and note the version, language, window size, and starting state with the working files. Use meaningful alt text and keep the page usable without the images.

- For guides, move only reviewed images into the article's asset directory. Use the authoring conventions in `docs/user-manual/README.md` when present.
- For the website, follow [App screenshots](../../../../website/README.md#app-screenshots). Reuse a reviewed capture only if it matches the example. For a new capture, use an isolated fixture that fits this page, convert the approved PNG to lossless WebP, and record its provenance, dimensions and checksum in `website/media/manifest.json`. Check the image at desktop and mobile widths. If the text is hard to read on a phone, compare a closer crop with a capture of the same state in a narrower app window. Keep the decision visible in both crops and the full window available in the viewer. Identify the actual capture platform regardless of the website viewport. A screenshot of the rendered page is for layout review, not a substitute for an app capture.

If a useful image cannot be captured, keep the page complete in text and report the missing state and concrete blocker in the delivery reply. Do not leave an image placeholder or claim the image was created.
