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
  const signIn = async (
    creator,
    { advance = true, codeAction = "code" } = {},
  ) => {
    await mark("sign-in-address");
    await fill('dialog[open] input[inputmode="email"]', await fixture("email"));
    await click("Sign in");
    await wait(
      () => button("Verify code") || button("Sign in with a new code"),
      "No sign-in code step or saved session",
    );
    if (button("Sign in with a new code")) {
      if (creator)
        throw new Error("Expected an account without a saved sign-in");
      await click("Sign in with a new code");
    }
    await mark("sign-in-mail");
    await heading("Check your email");
    const code = await fixture(codeAction);
    if (creator && window.syncSmokeStep === "restart")
      signInMailObservedAt = performance.now();
    await fill('dialog[open] input[autocomplete="one-time-code"]', code);
    if (button("Create account"))
      throw new Error("Account creation was offered before email verification");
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
    checkpoint = "synchronization settings";
    await wait(() => {
      const page = document.querySelector(".settings-page-heading h2");
      if (visible(page) && text(page) === "Synchronization") return true;
      const category = button("Synchronization");
      if (category && !category.disabled) category.click();
      return false;
    }, "Synchronization settings did not open");
  };
  const setupStatus = (scope) =>
    invoke("workspace_sync_setup", { scope, request: { action: "status" } });
  const runtimeStatus = (scope) =>
    invoke("workspace_sync_runtime", { scope, request: { action: "status" } });
  const devices = async () => {
    await mark("read-device-list");
    await wait(async () => {
      const error = document.querySelector("dialog.error-dialog[open]");
      if (error) {
        const message = error.querySelector("p")?.textContent?.trim();
        const category =
          new Map([
            [
              "Another sync action is in progress. Try again when it’s finished.",
              "busy",
            ],
            [
              "Couldn’t check the synced copy. You can try checking again.",
              "lookup",
            ],
            ["Couldn’t load the devices with sync access. Try again.", "list"],
            [
              "Sign in again with the account linked to this workspace.",
              "sign-in-required",
            ],
          ]).get(message) ?? "other";
        await mark(`device-list-error-${category}`);
        throw new Error("Device management reported an error");
      }
      if (
        visible(document.querySelector('dialog[open] input[inputmode="email"]'))
      )
        throw new Error(
          "Device management requested an email for a saved sign-in",
        );
      return [
        ...document.querySelectorAll(".sync-management-devices strong"),
      ].some((node) => visible(node) && text(node) === "This device");
    }, "The service did not list the current device");
  };
  const verifyLegacySignIn = async () => {
    await mark("hold-legacy-sign-in");
    await wait(
      async () => (await fixture("holdLegacySignIn")) === "held",
      "The account lease did not become available",
    );
    try {
      await click("Manage synced copy");
      await fill(
        'dialog[open] input[inputmode="email"]',
        await fixture("email"),
      );
      await mark("legacy-saved-sign-in");
      await click("Sign in");
      await wait(() => {
        if (
          document.querySelector("dialog.error-dialog[open]") ||
          button("Verify code")
        )
          throw new Error(
            "A saved sign-in must not fail or request another code",
          );
        return button("Continue");
      }, "Saved sign-in was not available");
    } finally {
      await fixture("releaseLegacySignIn");
    }
    await mark("manage-devices-after-legacy-sign-in");
    await click("Continue");
    await devices();
    await fixture("assertSignInCount");
  };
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
  const verifyPublication = (scope, dialog, start) =>
    window.waitForSyncSmokePublication({
      scope,
      listen: listenForPublication,
      start,
      wait,
      readStatus: () => setupStatus(scope),
      readDialog: () => ({
        errorOpen: !!document.querySelector("dialog.error-dialog[open]"),
        confirmationOpen: dialog.isConnected && dialog.open,
        otherOpen: !!document.querySelector("dialog[open]"),
      }),
      report: (category) =>
        invoke("smoke_progress", { stage: `sync-publication-${category}` }),
    });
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
    const reopening =
      step === "returning-chooser" ||
      step === "receiver-resume-chooser" ||
      step === "resume-setup-chooser" ||
      step === "quota-check-chooser";
    const chooser =
      deletion ||
      step === "restore" ||
      step === "pair" ||
      reopening ||
      step === "restart-restore" ||
      step === "quota-restore";
    const state = await wait(async () => {
      const snapshot = await invoke("workspace_snapshot");
      return (
        snapshot.ready &&
        (chooser ? !snapshot.current : snapshot.current) &&
        snapshot
      );
    }, "Native workspace window not ready");
    await invoke("smoke_window_state", { focus: true });
    if (reopening) {
      const name =
        step === "receiver-resume-chooser" ? "Paired garden" : "Garden";
      if (!state.open.some((workspace) => workspace.name === name)) {
        await mark("open-remembered-workspace");
        const remembered = state.known.filter(
          (workspace) => workspace.name === name,
        );
        if (remembered.length !== 1) {
          await mark("remembered-workspace-not-listed");
          throw new Error("Expected one remembered workspace");
        }
        if (
          !(await invoke("workspace_action", {
            action: "open",
            id: remembered[0].id,
          }))
        ) {
          throw new Error("Remembered workspace did not open");
        }
      }
      if (step === "receiver-resume-chooser")
        await window.syncSmokePair.reopenAfterClose(
          fixture,
          mark,
          "reopenPaused",
        );
      return;
    } else if (step === "copy-deletion-restored") {
      const scope = state.current.id;
      const note = await invoke("files_request", {
        request: { workspaceId: scope, operation: "read", path: "gate.md" },
      });
      if (
        note.status !== "ok" ||
        note.document.version.text !== "The garden gate opens at ten.\n"
      )
        throw new Error(
          "The downloaded copy did not contain the expected note",
        );
      await mark("close-copy-downloaded-before-deletion");
      await wait(async () => {
        const { status } = await runtimeStatus(scope);
        return status?.phase === "quiet" && status.lastIntegratedAt;
      }, "The downloaded copy was not confirmed");
      void invoke("workspace_action", { action: "close", id: scope }).catch(
        () => {},
      );
      return;
    } else if (step === "restored") {
      await mark("restored-workspace");
      await settings();
      const status = await setupStatus(state.current.id);
      if (status.kind !== "status" || status.status !== "linked")
        throw new Error("Restored workspace is not linked");
    } else if (step === "quota-check") {
      const scope = state.current.id;
      await settings();
      const original = await wait(async () => {
        const { status } = await runtimeStatus(scope);
        return status?.phase === "quiet" && status.lastIntegratedAt && status;
      }, "Initial publication was not confirmed");
      await mark("exceed-storage-limit");
      await fixture("createLargeNote", scope);
      await mark("record-external-quota-fixture");
      const snapshot = await invoke("files_request", {
        request: { workspaceId: scope, operation: "snapshot" },
      });
      if (
        snapshot.status !== "ok" ||
        !snapshot.snapshot.entries.some(({ path }) => path === "large-note.bin")
      )
        throw new Error("The local file was not recorded");
      await mark("wait-for-service-storage-limit");
      let previousPhase;
      const rejected = async () => {
        const { status } = await runtimeStatus(scope);
        if (status?.lastIntegratedAt !== original.lastIntegratedAt)
          throw new Error("Quota rejection advanced the confirmed workspace");
        if (status?.phase && previousPhase !== status.phase) {
          previousPhase = status.phase;
          await mark(`quota-${previousPhase}`);
        }
        return status?.phase === "serviceStorageFull" && status;
      };
      await wait(rejected, "The service did not report its storage limit", {
        timeout: 60000,
      });
      if (document.querySelector("dialog.error-dialog[open]"))
        throw new Error("The background check opened a dialog");
      await mark("retry-upload-over-service-limit");
      await click("Check again");
      const dialog = await wait(
        async () =>
          (await rejected()) &&
          document.querySelector("dialog.error-dialog[open]"),
        "The failed check did not open an error dialog",
        { timeout: 60000 },
      );
      if (
        !dialog.textContent.includes(
          "A storage limit on the synchronization service blocked the transfer.",
        )
      )
        throw new Error(
          "The dialog did not identify the service storage limit",
        );
      await click("Dismiss", dialog);
      await fixture("assertSignInCount");
    } else if (step === "resume-setup") {
      await settings();
      await mark("resume-persisted-first-upload");
      await click("Continue setup");
      const dialog = await wait(() => {
        if (
          button("Verify code") ||
          button("Start upload") ||
          document.querySelector("dialog.error-dialog[open]")
        )
          throw new Error("Setup did not reuse the existing upload");
        return button("Resume upload")?.closest("dialog[open]");
      }, "The original upload did not become available");
      await verifyPublication(state.current.id, dialog, () =>
        click("Resume upload", dialog),
      );
      await verifyLegacySignIn();
    } else if (step === "replace-key") {
      await settings();
      await mark("prepare-replacement-key");
      await click("Replace recovery key");
      await heading("Save the new recovery key");
      const form = document.querySelector("dialog[open] .replacement-key");
      const confirm = [
        ...document.querySelectorAll("dialog[open] button"),
      ].find((item) => item.form === form);
      if (!confirm?.disabled)
        throw new Error("Replacement can be submitted without saving the key");
      await fixture(
        "saveReplacementKey",
        form.querySelector("code").textContent.trim(),
      );
      form.querySelector('input[type="checkbox"]').click();
      await mark("confirm-replacement-key");
      await click(
        "Replace recovery key",
        document.querySelector("dialog[open]"),
      );
      await wait(
        () =>
          [...document.querySelectorAll('[role="status"]')].some(
            (item) =>
              visible(item) &&
              text(item) === "Your recovery key replacement was confirmed.",
          ),
        "The new recovery key was not confirmed",
      );
      await fixture("assertSignInCount");
    } else if (step === "returning") {
      await mark("reopen-synced-workspace");
      if ((await invoke("sync_pilot_preference")) !== true)
        throw new Error(
          "The saved Sync preference did not survive the restart",
        );
      await mark("returning-binding");
      await wait(
        async () => {
          const status = await setupStatus(state.current.id);
          if (status.kind !== "status") throw new Error("No binding status");
          if (["linked", "published"].includes(status.status)) return true;
          if (status.status === "pending" && !status.transfer) return false;
          const category = status.status === "local" ? "local" : "unavailable";
          await mark(`returning-binding-${category}`);
          throw new Error(
            "The workspace is no longer linked after the restart",
          );
        },
        "The saved binding did not become available",
        { timeout: 10000, interval: 150 },
      );
      const scope = state.current.id;
      const background = await runtimeStatus(scope);
      await mark(
        `returning-initial-${background.status?.phase ?? "no-status"}`,
      );
      for (const [source, request] of [
        ["profile", { action: "savedAccounts" }],
        ["workspace", { action: "savedAccounts", scope }],
      ]) {
        const reply = await invoke("sync_account", { request }).catch(
          () => null,
        );
        await mark(
          `returning-${source}-sign-ins-${reply?.emails?.length ?? "error"}`,
        );
      }
      await settings();
      await mark("manage-devices-after-process-restart");
      await click("Manage synced copy");
      await devices();
      await fixture("assertSignInCount");
      await mark("returning-background-sync");
      let previous;
      await wait(
        async () => {
          const reply = await runtimeStatus(scope);
          const phase = reply.status?.phase ?? "no-status";
          if (phase !== previous) await mark(`returning-background-${phase}`);
          previous = phase;
          return phase === "quiet" && !reply.status.knownPending;
        },
        "Returning client did not finish its background synchronization",
        { timeout: 70000, interval: 150 },
      );
    } else if (step === "receiver" || step === "receiver-resume") {
      const args = { state, mark, settings, heading, click, fixture, signIn };
      if (step === "receiver" && (await fixture("pair-authorization"))) {
        await window.syncSmokePair.authorization(args, "receiver");
      } else {
        await window.syncSmokePair.receiver({
          ...args,
          resumed: step === "receiver-resume",
        });
        return;
      }
    } else {
      await mark("pilot");
      if (
        (await invoke("sync_pilot_preference")) !== false ||
        (await invoke("sync_pilot_preference", { enabled: true })) !== true
      )
        throw new Error("Pilot was not explicitly enabled");
      if (
        step === "setup" ||
        step === "quota-setup" ||
        step === "publisher" ||
        step === "restart"
      ) {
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
        if (step === "setup" || step === "quota-setup") {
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
        await verifyPublication(state.current.id, dialog, async () => {
          await click("Start upload", dialog);
          checkpoint = "publication";
          await invoke("smoke_progress", {
            stage: `sync-publication-form-${submission}`,
          });
        });
        if (step === "setup") {
          await verifyLegacySignIn();
        } else if (step === "restart") {
          await window.syncSmokeRestart({
            state,
            mark,
            heading,
            click,
            button,
            fill,
            fixture,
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
          download,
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
        const recoveryKey = await fixture("readKey");
        if (step === "restore") {
          await mark("reject-previous-recovery-key");
          await fill(
            '.restore input[type="password"]',
            await fixture("readOldKey"),
          );
          await click("Unlock");
          await wait(() => {
            if (button("Download and open"))
              throw new Error("An incorrect key unlocked the copy");
            return (
              document
                .querySelector('.restore input[type="password"]')
                ?.getAttribute("aria-invalid") === "true"
            );
          }, "The key field did not report that the key was rejected");
        }
        await mark("unlock-and-download");
        await fill('.restore input[type="password"]', recoveryKey);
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
