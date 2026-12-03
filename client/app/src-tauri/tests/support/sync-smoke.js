(async () => {
  if (window.syncSmokeRunning) return;
  window.syncSmokeRunning = true;
  const { invoke, wait } = window.nativeSmokeWait;
  let signInMailObservedAt;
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
  const click = async (label, root = document) => {
    checkpoint = `action: ${label}`;
    const control = await wait(() => {
      const buttonForLabel = button(label, root);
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
    return field;
  };
  const fixture = (action, key) => invoke("smoke_sync", { action, key });
  const signIn = async (creator, saved = false, { advance = true } = {}) => {
    await mark("sign-in-address");
    const email = await fill(
      "dialog[open] input[type=email]",
      await fixture("email"),
    );
    if (saved) {
      if (window.syncSmokeStep !== "restart") {
        await click("Use saved sign-in");
        if (advance) await click("Continue");
        return;
      }
      const dialog = email.closest("dialog");
      let submitted = false;
      email.form?.addEventListener(
        "submit",
        () => {
          submitted = true;
        },
        { once: true },
      );
      await click("Use saved sign-in", dialog);
      await mark(
        submitted
          ? "restart-saved-sign-in-submitted"
          : "restart-saved-sign-in-no-submit",
      );
      await wait(async () => {
        const error = document.querySelector("dialog.error-dialog[open]");
        if (error) {
          const label = error
            .querySelector('[role="alert"]')
            ?.textContent.trim();
          await mark(
            label ===
              "There’s no saved sign-in for this email on this device. Send a code to sign in."
              ? "restart-saved-sign-in-missing"
              : "restart-saved-sign-in-error-dialog",
          );
          throw new Error("Could not use the saved sign-in");
        }
        const next = button("Continue", dialog);
        return dialog.open && next && !next.disabled;
      }, "Saved sign-in did not become ready");
      await mark("restart-saved-sign-in-ready");
      if (advance) await click("Continue", dialog);
      return;
    }
    await click("Send code");
    await mark("sign-in-mail");
    await heading("Check your email");
    const code = await fixture("code");
    if (creator && window.syncSmokeStep === "restart")
      signInMailObservedAt = performance.now();
    await fill('dialog[open] input[autocomplete="one-time-code"]', code);
    await mark("sign-in-verify");
    await click("Verify code");
    if (creator) {
      await mark("sign-in-create");
      await click("Create account");
    }
    await mark("sign-in-continue");
    if (advance) await click("Continue");
    else await heading("Situate account");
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
  const setupStatus = (scope) =>
    invoke("workspace_sync_setup", { scope, request: { action: "status" } });
  const listenForPublication = async (receive) => {
    const event = "workspace-sync-published";
    const ipc = window.__TAURI_INTERNALS__;
    const handler = ipc.transformCallback(({ payload }) => receive(payload));
    let eventId;
    try {
      eventId = await invoke("plugin:event|listen", {
        event,
        target: { kind: "Any" },
        handler,
      });
    } catch (error) {
      ipc.unregisterCallback(handler);
      throw error;
    }
    return async () => {
      try {
        await invoke("plugin:event|unlisten", { event, eventId });
      } finally {
        ipc.unregisterCallback(handler);
      }
    };
  };
  const openCatalog = async () => {
    await mark("restore-account");
    await wait(() => {
      document.querySelector(".unfolding-place button.skip")?.click();
      return document.querySelector(".workspace-entry");
    }, "Workspace chooser did not open");
    await click("Bring a workspace from sync");
    await signIn(false);
    await mark("restore-catalog");
    await heading("Synced workspaces");
  };
  const download = async (name) => {
    await heading("Choose where to save this workspace");
    await fill(".restore input", name);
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
  };
  try {
    const step = window.syncSmokeStep;
    const deletion = step === "copy-deletion" || step === "account-deletion";
    const chooser =
      deletion ||
      step === "restore" ||
      step === "pair" ||
      step === "restart-restore";
    const state = await wait(async () => {
      const snapshot = await invoke("workspace_snapshot");
      return (
        snapshot.ready &&
        (chooser ? !snapshot.current : snapshot.current) &&
        snapshot
      );
    }, "Native workspace window not ready");
    await invoke("smoke_window_state", { focus: true });
    if (step === "restored") {
      await mark("restored-workspace");
      await settings();
      const status = await setupStatus(state.current.id);
      if (status.kind !== "status" || status.status !== "linked")
        throw new Error("Restored workspace is not linked");
    } else if (step === "receiver") {
      await window.syncSmokePair.receiver({
        state,
        mark,
        settings,
        heading,
        click,
        fixture,
      });
      return;
    } else {
      await mark("pilot");
      if (
        (await invoke("sync_pilot_preference")) !== false ||
        (await invoke("sync_pilot_preference", { enabled: true })) !== true
      )
        throw new Error("Pilot was not explicitly enabled");
      if (step === "setup" || step === "publisher" || step === "restart") {
        await mark("setup-status");
        const status = await setupStatus(state.current.id);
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
        if (step === "setup") {
          await fixture(
            "saveKey",
            dialog.querySelector("code")?.textContent.trim(),
          );
        }
        let submission = start.form ? "no-submit" : "no-form";
        start.form?.addEventListener(
          "submit",
          () => {
            submission = "submitted";
          },
          { once: true },
        );
        start.form?.addEventListener(
          "invalid",
          () => {
            submission = "invalid";
          },
          { capture: true, once: true },
        );
        dialog.querySelector('[role="checkbox"], input[type=checkbox]').click();
        await mark("publication");
        await window.waitForSyncSmokePublication({
          scope: state.current.id,
          listen: listenForPublication,
          start: async () => {
            await click("Start upload", dialog);
            checkpoint = "publication";
            await invoke("smoke_progress", {
              stage: `sync-publication-form-${submission}`,
            });
          },
          wait,
          readStatus: () => setupStatus(state.current.id),
          readDialog: () => ({
            errorOpen: !!document.querySelector("dialog.error-dialog[open]"),
            confirmationOpen: dialog.isConnected && dialog.open,
            otherOpen: !!document.querySelector("dialog[open]"),
          }),
          report: (category) =>
            invoke("smoke_progress", { stage: `sync-publication-${category}` }),
        });
        if (step === "restart") {
          await window.syncSmokeRestart({
            state,
            mark,
            heading,
            click,
            button,
            fill,
            fixture,
            signIn,
            setupStatus,
            signInMailObservedAt,
          });
        } else if (step === "publisher") {
          await window.syncSmokePair.publisher({
            state,
            mark,
            heading,
            click,
            fixture,
            signIn,
          });
        }
      } else if (deletion) {
        await window.syncSmokeDeletion({
          step,
          mark,
          heading,
          button,
          click,
          fill,
          fixture,
          signIn,
        });
      } else if (step === "pair") {
        await window.syncSmokePair.chooser({
          mark,
          heading,
          click,
          fixture,
          openCatalog,
          download,
        });
        return;
      } else {
        await openCatalog();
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
        if (step === "restart-restore") {
          await mark("restart-restore-successor");
          const expected = (await fixture("restartCopy")).replaceAll("-", "");
          const displayed = document
            .querySelector(".restore > p > code")
            ?.textContent.replace(/\s/gu, "");
          if (displayed !== expected)
            throw new Error("Catalog did not identify the successor copy");
        }
        await click("Use recovery key");
        await mark("unlock-and-download");
        await fill('.restore input[type="password"]', await fixture("readKey"));
        await click("Unlock");
        await download("Restored garden");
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
