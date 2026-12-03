(async () => {
  if (window.syncSmokeRunning) return;
  window.syncSmokeRunning = true;
  const { invoke, wait } = window.nativeSmokeWait;
  let checkpoint = "readiness";
  const mark = async (stage) => {
    checkpoint = stage;
    await invoke("smoke_progress", { stage: `sync-${stage}` });
  };
  const visible = (element) =>
    element?.getClientRects().length && !element.closest("[inert]");
  const text = (element) => {
    const label = (element.querySelector("strong") ?? element).cloneNode(true);
    for (const decoration of label.querySelectorAll('[aria-hidden="true"]'))
      decoration.remove();
    return label.textContent.trim();
  };
  const button = (label, root = document) =>
    [...root.querySelectorAll("button")].find(
      (element) =>
        visible(element) &&
        (element.getAttribute("aria-label") === label ||
          text(element) === label),
    );
  const click = async (label) => {
    checkpoint = `action: ${label}`;
    const control = await wait(() => {
      const buttonForLabel = button(label);
      return buttonForLabel && !buttonForLabel.disabled && buttonForLabel;
    }, `Action not ready: ${label}`);
    control.click();
  };
  const heading = (label, timeout = 15000) => {
    checkpoint = `heading: ${label}`;
    return wait(
      () =>
        [...document.querySelectorAll("h1, h2, h3")].some(
          (node) => visible(node) && text(node) === label,
        ),
      `Heading not visible: ${label}`,
      { timeout },
    );
  };
  const fill = async (selector, value) => {
    const field = await wait(() => {
      const node = document.querySelector(selector);
      return visible(node) && !node.readOnly && node;
    }, "Input not ready");
    field.value = value;
    field.dispatchEvent(new Event("input", { bubbles: true }));
  };
  const fixture = (action, key) => invoke("smoke_sync", { action, key });
  const signIn = async (creator) => {
    await mark("sign-in-address");
    await fill("dialog[open] input[type=email]", await fixture("email"));
    await click("Send code");
    await mark("sign-in-mail");
    await heading("Check your email");
    await fill(
      'dialog[open] input[autocomplete="one-time-code"]',
      await fixture("code"),
    );
    await mark("sign-in-verify");
    await click("Verify code");
    if (creator) {
      await mark("sign-in-create");
      await click("Create account");
    }
    await mark("sign-in-continue");
    await click("Continue");
  };
  const settings = async () => {
    checkpoint = "workspace navigation";
    const navigation = await wait(
      () => button("Settings") || button("Open navigation"),
      "Workspace navigation did not become available",
    );
    if (navigation.getAttribute("aria-label") === "Open navigation")
      navigation.click();
    await click("Settings");
    await click("Synchronization");
  };
  try {
    const step = window.syncSmokeStep;
    const state = await wait(async () => {
      const snapshot = await invoke("workspace_snapshot");
      return (
        snapshot.ready &&
        (step === "restore" ? !snapshot.current : snapshot.current) &&
        snapshot
      );
    }, "Native workspace window not ready");
    await invoke("smoke_window_state", { focus: true });
    if (step === "restored") {
      await mark("restored-workspace");
      await settings();
      await heading("Linked to a synced copy");
    } else {
      await mark("pilot");
      if (
        (await invoke("sync_pilot_preference")) !== false ||
        (await invoke("sync_pilot_preference", { enabled: true })) !== true
      )
        throw new Error("Pilot was not explicitly enabled");
      if (step === "setup") {
        await mark("setup-status");
        const status = await invoke("workspace_sync_setup", {
          scope: state.current.id,
          request: { action: "status" },
        });
        if (status.kind !== "status" || status.status !== "local")
          throw new Error("Synthetic workspace is not available for setup");
        await mark("setup-settings");
        await settings();
        await heading("Only on this device");
        await click("Set up synchronization");
        await signIn(true);
        await mark("confirm-recovery-key");
        await heading("Save a recovery key");
        const dialog = document.querySelector("dialog[open]");
        const start = button("Start upload", dialog);
        if (!start?.disabled)
          throw new Error("Upload was enabled before key confirmation");
        await fixture(
          "saveKey",
          dialog.querySelector("code")?.textContent.trim(),
        );
        dialog.querySelector('[role="checkbox"], input[type=checkbox]').click();
        await click("Start upload");
        await mark("publication");
        await heading("First upload complete", 60000);
      } else {
        await mark("restore-account");
        await wait(() => {
          document.querySelector(".unfolding-place button.skip")?.click();
          return document.querySelector(".workspace-entry");
        }, "Workspace chooser did not open");
        await click("Bring a workspace from sync");
        await signIn(false);
        await mark("restore-catalog");
        await heading("Synced workspaces");
        const copies = await wait(() => {
          const entries = [
            ...document.querySelectorAll(".restore-catalog button"),
          ];
          return entries.length && entries;
        }, "Published copy not listed");
        if (copies.length !== 1)
          throw new Error("Expected exactly one published copy");
        copies[0].click();
        await heading("Unlock this workspace");
        await click("Use recovery key");
        await mark("unlock-and-download");
        await fill('.restore input[type="password"]', await fixture("readKey"));
        await click("Unlock");
        await heading("Choose where to save this workspace");
        await fill(".restore input", "Restored garden");
        await mark("download");
        await click("Download and open");
        checkpoint = "opening downloaded workspace";
        await wait(
          () => {
            if (document.querySelector("dialog.error-dialog[open]"))
              throw new Error("Download reported an error");
            return !document.querySelector(".restore");
          },
          "The restore chooser did not close",
          { timeout: 60000 },
        );
        // The newly opened workspace verifies its own binding.
        return;
      }
    }
    await invoke("finish_smoke_test", { error: null });
  } catch {
    // Values typed into the sign-in and recovery fields must not enter the smoke report.
    await invoke("finish_smoke_test", {
      error: `Synchronization smoke failed at ${checkpoint}`,
    });
  }
})();
