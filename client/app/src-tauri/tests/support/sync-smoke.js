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
  const fixture = (action, key) => {
    const timeout =
      window.syncSmokeHosted && action === "upgrade"
        ? 630000
        : window.syncSmokeHosted && action === "code"
          ? 140000
          : 10000;
    return invoke("smoke_sync", { action, key }, { timeout });
  };
  const signIn = async (
    creator,
    { accountPage = false, emailAction = "email", codeAction = "code" } = {},
  ) => {
    await mark("sign-in-address");
    await fill(
      'dialog[open] input[inputmode="email"]',
      await fixture(emailAction),
    );
    await click(
      accountPage ? "Send code" : "Sign in",
      document.querySelector("dialog[open]"),
    );
    await wait(() => {
      if (document.querySelector("dialog.error-dialog[open]"))
        throw new Error("Sign-in reported an unexpected error");
      return button("Verify code");
    }, "No sign-in result");
    await mark("sign-in-mail");
    await heading("Check your email");
    const code = await fixture(codeAction);
    if (creator && window.syncSmokeStep === "restart")
      signInMailObservedAt = performance.now();
    const field = 'dialog[open] input[autocomplete="one-time-code"]';
    if (window.syncSmokeStep === "restore" && codeAction === "code") {
      await mark("second-sign-in-reject-wrong-code");
      await fill(field, code === "000000" ? "000001" : "000000");
      await click("Verify code");
      await wait(
        () =>
          document.querySelector(field)?.getAttribute("aria-invalid") ===
          "true",
        "The rejected code did not leave the receiver on the verification step",
      );
    }
    await fill(field, code);
    if (button("Create account"))
      throw new Error("Account creation was offered before email verification");
    await mark("sign-in-verify");
    await click("Verify code");
    if (creator && window.syncSmokeHosted) {
      await wait(
        () =>
          button("Create account") ||
          !document.querySelector("dialog[open] .sync-sign-in"),
        "Email verification did not finish",
      );
    }
    if (creator && (!window.syncSmokeHosted || button("Create account"))) {
      await mark("sign-in-create");
      await click("Create account");
    }
    await wait(() => {
      if (document.querySelector("dialog.error-dialog[open]"))
        throw new Error("Sign-in was not confirmed");
      return !document.querySelector("dialog[open] .sync-sign-in");
    }, "Sign-in did not return to the original task");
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
  const runtimeStatus = (scope, action = "status") =>
    invoke("workspace_sync_runtime", { scope, request: { action } });
  // A verified, idle client can switch from stream to Git fingerprints.
  // Compare the two persisted cursors only after both clients finish a check.
  const checkIntegrated = async (scope) => {
    const { status: started } = await runtimeStatus(scope, "syncNow");
    if (!started?.checkId) throw new Error("No synchronization check started");
    await wait(async () => {
      const { status } = await runtimeStatus(scope);
      return (
        status?.checkId === started.checkId &&
        status.phase === "quiet" &&
        status.lastIntegratedAt &&
        !status.knownPending
      );
    }, "The workspace did not finish verifying its published revision");
  };
  const onlineCopy = async () => {
    await mark("check-online-copy");
    await wait(() => {
      if (
        document.querySelector("dialog.error-dialog[open]") ||
        visible(document.querySelector('dialog[open] input[inputmode="email"]'))
      )
        throw new Error("Online copy management did not use the saved sign-in");
      return button("Delete online copy");
    }, "The online copy was not available");
  };
  const verifyLegacySignIn = async () => {
    await onlineCopy();
    await click("Appearance");
    await heading("Appearance");
    await mark("hold-legacy-sign-in");
    await wait(
      async () => (await fixture("holdLegacySignIn")) === "held",
      "The account lease did not become available",
    );
    try {
      await click("Synchronization");
      await heading("Online copy");
      await click("Sign in to manage the online copy");
      await mark("legacy-enter-address");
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
        return !document.querySelector("dialog[open] .sync-sign-in");
      }, "Saved sign-in was not available");
    } finally {
      await fixture("releaseLegacySignIn");
    }
    await mark("review-online-copy-after-legacy-sign-in");
    await onlineCopy();
    await fixture("assertSignInCount");
    await mark("review-account-from-workspace");
    await click("Situate account");
    const email = await fixture("email");
    const actions = await wait(
      () => button(`Account actions for ${email}`),
      "Linked account was not listed",
    );
    actions.click();
    await click("Delete account");
    await wait(() => {
      if (document.querySelector("dialog.error-dialog[open]"))
        throw new Error("Account review failed");
      return document.querySelector("dialog[open] .affected-workspaces li");
    }, "The review did not list the published copy");
    await click("Cancel", document.querySelector("dialog[open]"));
    await wait(
      () => button(`Account actions for ${email}`),
      "Cancelled review did not return to the account",
    );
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
  async function observeSyncIpc(command, action, perform) {
    const endpoint = window.__TAURI_INTERNALS__.convertFileSrc(command, "ipc");
    const original = window.fetch;
    let observed;
    window.fetch = async (url, options) => {
      const response = await original.call(window, url, options);
      if (url === endpoint && response.headers.get("Tauri-Response") === "ok") {
        const { request } = JSON.parse(options.body);
        if (request?.action === action)
          observed = { request, reply: await response.clone().json() };
      }
      return response;
    };
    try {
      await perform();
      return await wait(() => observed, "The expected sync action did not run");
    } finally {
      window.fetch = original;
    }
  }
  const selectCatalogCopy = async (unlocked = false) => {
    const copies = await wait(() => {
      const entries = [...document.querySelectorAll(".restore-catalog button")];
      return entries.length && entries;
    }, "Published copy not listed");
    if (copies.length !== 1)
      throw new Error("Expected exactly one published copy");
    const name = text(
      copies[0].closest("li").querySelector(".sync-identity-name"),
    );
    const { request } = await observeSyncIpc("sync_restore", "access", () =>
      copies[0].click(),
    );
    await heading(
      unlocked
        ? "Choose where to save this workspace"
        : "Unlock this workspace",
    );
    if (
      text(document.querySelector(".restore-selection .sync-identity-name")) !==
      name
    )
      throw new Error("The selected workspace name changed");
    return { copy: request.selected.copy.replaceAll("-", ""), name };
  };
  const waitForChooser = () =>
    wait(() => {
      document.querySelector(".unfolding-place button.skip")?.click();
      return document.querySelector(".workspace-entry");
    }, "Workspace chooser did not open");
  const openCatalog = async () => {
    await mark("restore-account");
    await waitForChooser();
    if (window.syncSmokeStep === "restore") {
      await click("Application actions");
      await click("Situate account");
      await click("Sign in");
      await signIn(false, { accountPage: true });
      const address = await fixture("email");
      await wait(
        () => button(`Account actions for ${address}`),
        "Account did not appear after sign-in",
      );
      await click("Close", document.querySelector(".entry-account"));
      if ((await fixture("holdLegacySignIn")) !== "held")
        throw new Error("Could not hold the receiver account lease");
      let dialog;
      try {
        await mark("restore-catalog-with-account-busy");
        await click("Bring a workspace from sync");
        await fill('dialog[open] input[inputmode="email"]', address);
        await click("Sign in");
        dialog = await wait(
          () => document.querySelector("dialog.error-dialog[open]"),
          "The occupied account did not report a catalog blockage",
        );
        if (
          !dialog.textContent.includes("Another sync action is in progress.") ||
          button("Sign in to Situate", dialog)
        )
          throw new Error(
            "The catalog reported the wrong cause for an occupied account",
          );
      } finally {
        await fixture("releaseLegacySignIn");
      }
      await click("Dismiss", dialog);
      await mark("restore-catalog-retry-with-saved-account");
      await click("Retry");
      await wait(() => {
        if (
          document.querySelector("dialog.error-dialog[open]") ||
          button("Verify code")
        )
          throw new Error(
            "The catalog retry did not reuse the authenticated account",
          );
        return document.querySelectorAll(".restore-catalog li").length > 0;
      }, "The authenticated account did not recover its catalog");
      await fixture("assertSignInCount");
      const { copy: original } = await selectCatalogCopy();
      await click("Back");
      await mark("restore-change-account");
      await click("Change account");
      await click("Add another account");
      await signIn(true, {
        emailAction: "otherEmail",
        codeAction: "otherCode",
      });

      const selected = await fixture("otherEmail");
      await wait(
        () =>
          document.querySelector(".restore-account")?.textContent.trim() ===
            selected &&
          button("Change account") &&
          !button("Change account").disabled,
        "New sign-in did not open its own catalog",
      );
      await click("Change account");
      const choice = await wait(
        () => button(selected),
        "The second sign-in was not listed",
      );
      await mark("restore-expire-selected-account");
      await fixture("expireOtherSession");
      choice.click();
      const expired = await wait(
        () => document.querySelector("dialog.error-dialog[open]"),
        "The catalog request did not report the lost sign-in",
      );
      if (
        !expired
          .querySelector('[role="alert"]')
          ?.textContent.includes("Your sign-in is no longer active.") ||
        document.querySelector(".restore-catalog li")
      )
        throw new Error("Restore did not report the lost sign-in");
      await click("Sign in to Situate", expired);
      await click("Add another account");
      await signIn(false, {
        emailAction: "otherEmail",
        codeAction: "otherFreshCode",
      });

      await mark("restore-empty-catalog-for-other-account");
      const other = await fixture("otherEmail");
      await wait(() => {
        if (document.querySelector("dialog.error-dialog[open]"))
          throw new Error("The other account did not open its catalog");
        const restore = document.querySelector(".restore");
        return (
          restore?.querySelector(".restore-account")?.textContent.trim() ===
            other &&
          restore.textContent.includes(
            "No synced workspaces for this account.",
          ) &&
          !restore.querySelector(".restore-catalog li")
        );
      }, "The other account did not show an empty catalog");
      await mark("restore-return-to-original-account");
      await click("Change account");
      const email = await fixture("email");
      await wait(
        () => button(other) && button(email),
        "Both sign-ins were not offered",
      );
      await click(email);
      await wait(
        () =>
          document.querySelector(".restore-account")?.textContent.trim() ===
          email,
        "Restore did not return to the original account",
      );
      await fixture("assertSignInCount");
      return original;
    }
    await click("Bring a workspace from sync");
    if (["resume-restore", "repeat-restore"].includes(window.syncSmokeStep)) {
      await click(await fixture("email"));
    } else await signIn(false);
    await mark("restore-catalog");
    await heading("Synced workspaces");
  };
  const download = async (name, interrupt = false) => {
    await heading("Choose where to save this workspace");
    if (name !== undefined) await fill(".restore input", name);
    const destination = interrupt
      ? await wait(
          () => document.querySelector(".restore-path p")?.textContent.trim(),
          "The download destination was not displayed",
        )
      : undefined;
    await mark("download");
    await click("Download and open");
    if (interrupt) {
      await heading("Downloading workspace");
      await mark("interrupted-download");
      const dialog = await wait(async () => {
        const open = document.querySelector("dialog.error-dialog[open]");
        if (!open) return false;
        const message = open.querySelector('[role="alert"]')?.textContent;
        if (message?.includes("Couldn’t verify the selected folder.")) {
          await mark("default-destination-refused");
        }
        if (!message?.includes("Start the download again."))
          throw new Error("Download reported an unexpected error");
        return open;
      }, "The interrupted download did not report an error");
      await click("Dismiss", dialog);
      await heading("Choose where to save this workspace");
      const { known, open } = await invoke("workspace_snapshot");
      if (known.length || open.length)
        throw new Error(
          "The interrupted download registered or opened a workspace",
        );
      await mark("verify-interrupted-download-on-disk");
      await fixture("verifyInterruptedDownload", destination);
      await mark("download-to-new-folder");
      await fill(".restore input", "Fresh garden");
      await click("Download and open");
    }
    checkpoint = "opening downloaded workspace";
    await wait(
      () => {
        if (document.querySelector("dialog.error-dialog[open]"))
          throw new Error("Download reported an error");
        return !document.querySelector(".restore");
      },
      "The restore chooser did not close",
      { timeout: window.syncSmokeAging ? 420000 : 60000 },
    );
  };
  try {
    const step = window.syncSmokeStep;
    const deletion = step === "copy-deletion" || step === "account-deletion";
    const reopening =
      step === "open-restored" ||
      step === "returning-chooser" ||
      step === "folder-chooser" ||
      step === "receiver-resume-chooser" ||
      step === "resume-setup-chooser" ||
      step === "quota-check-chooser" ||
      step === "quota-local-chooser";
    const chooser =
      deletion ||
      step === "restore" ||
      step === "resume-restore" ||
      step === "repeat-restore" ||
      step === "pair" ||
      reopening ||
      step === "restart-restore" ||
      step === "quota-restore";
    const state = await wait(async () => {
      if (window.syncSmokeAging) checkpoint = "aging-readiness-snapshot";
      const snapshot = await invoke("workspace_snapshot");
      if (window.syncSmokeAging)
        checkpoint = snapshot.ready
          ? "aging-readiness-window"
          : "aging-readiness-startup";
      return (
        snapshot.ready &&
        (chooser ? !snapshot.current : snapshot.current) &&
        snapshot
      );
    }, "Native workspace window not ready");
    if (window.syncSmokeAging) await mark(`aging-ready-${step}`);
    await invoke("smoke_window_state", { focus: true });
    if (state.deviceSetup) {
      await click("Continue without AI");
      await wait(
        async () => !(await invoke("workspace_snapshot")).deviceSetup,
        "Device setup did not finish",
      );
    }
    if (reopening) {
      const name =
        step === "open-restored"
          ? "Second garden"
          : step === "folder-chooser"
            ? state.known.find((entry) => entry.name !== "Second garden")?.name
            : step === "receiver-resume-chooser"
              ? "Paired garden"
              : step === "quota-local-chooser"
                ? "Restored garden"
                : "Garden";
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
    } else if (step === "restored" || step === "restored-check") {
      await mark("restored-workspace");
      await settings();
      const status = await setupStatus(state.current.id);
      if (status.kind !== "status" || status.status !== "linked")
        throw new Error("Restored workspace is not linked");
      if (step === "restored-check") await checkIntegrated(state.current.id);
    } else if (step === "quota-check" || step === "quota-local") {
      const scope = state.current.id;
      const local = step === "quota-local";
      await settings();
      const original = await wait(async () => {
        const { status } = await runtimeStatus(scope);
        return status?.phase === "quiet" && status.lastIntegratedAt && status;
      }, "The confirmed workspace did not become quiet");
      let expectedPhase = "serviceStorageFull";
      if (local) {
        await mark("arm-local-capture-fault");
        expectedPhase = await fixture("armQuotaCaptureFault");
      } else {
        await mark("exceed-storage-limit");
        await fixture("createLargeNote", scope);
        await mark("record-external-quota-fixture");
        const snapshot = await invoke("files_request", {
          request: { workspaceId: scope, operation: "snapshot" },
        });
        if (
          snapshot.status !== "ok" ||
          !snapshot.snapshot.entries.some(
            ({ path }) => path === "large-note.bin",
          )
        )
          throw new Error("The local file was not recorded");
      }
      let previousPhase;
      const observed = async () => {
        const { status } = await runtimeStatus(scope);
        if (
          status?.bindingId !== original.bindingId ||
          status.lastIntegratedAt !== original.lastIntegratedAt ||
          (local && status.knownPending)
        )
          throw new Error(
            "The check changed the confirmed workspace or queued a mutation",
          );
        if (previousPhase !== status.phase) {
          previousPhase = status.phase;
          await mark(`quota-${previousPhase}`);
        }
        return status;
      };
      const errorDialog = () =>
        document.querySelector("dialog.error-dialog[open]");
      await mark(`wait-for-${expectedPhase}`);
      const background = await wait(
        async () => {
          if (errorDialog())
            throw new Error("The background check opened a dialog");
          const status = await observed();
          return status.phase === expectedPhase && status;
        },
        "The background check did not report its limit",
        { timeout: 60000 },
      );
      await mark(`retry-${expectedPhase}`);
      await click("Check again");
      const dialog = await wait(
        async () => {
          const status = await observed();
          return (
            status.phase === expectedPhase &&
            status.checkId > (background.checkId ?? 0) &&
            errorDialog()
          );
        },
        "The failed check did not open an error dialog",
        { timeout: 60000 },
      );
      const message = {
        serviceStorageFull: "Your sync storage is full.",
        localStorageFull: "This device ran out of space while synchronizing.",
        snapshotTooLarge:
          "There’s too much data to sync this workspace in one update.",
      }[expectedPhase];
      if (!message || !dialog.textContent.includes(message))
        throw new Error(
          "The dialog did not identify the synchronization limit",
        );
      const failed = await observed();
      await click("Dismiss", dialog);
      if (local) {
        await mark(`clear-${expectedPhase}`);
        await fixture("clearQuotaCaptureFault");
        await click("Check again");
        await wait(async () => {
          if (errorDialog())
            throw new Error("The recovered check opened a dialog");
          const status = await observed();
          return status.phase === "quiet" && status.checkId > failed.checkId;
        }, "The workspace did not recover after clearing the local limit");
        await mark(`recovered-${expectedPhase}`);
      } else {
        await fixture("assertSignInCount");
      }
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
      await checkIntegrated(state.current.id);
      await mark("prepare-replacement-key");
      let preparing = false;
      let retried = false;
      const form = await wait(async () => {
        const dialog = document.querySelector("dialog.error-dialog[open]");
        if (dialog) {
          const message = dialog.querySelector('[role="alert"]')?.textContent;
          if (
            retried ||
            !message?.includes("Synchronization is busy for this workspace.")
          ) {
            await mark(
              retried
                ? "replacement-retry-failed"
                : message?.includes("Sign in again")
                  ? "replacement-session-expired"
                  : "replacement-preparation-error",
            );
            throw new Error("Could not prepare key replacement");
          }
          await mark("replacement-blocked-by-sync");
          await click("Dismiss", dialog);
          retried = true;
          preparing = false;
          return false;
        }
        if (!preparing) {
          const { status } = await runtimeStatus(state.current.id);
          if (status?.phase !== "quiet" || status.knownPending) return false;
          await click("Replace recovery key");
          await mark("replacement-key-requested");
          preparing = true;
        }
        if (document.querySelector('dialog[open] input[inputmode="email"]'))
          checkpoint = "replacement-sign-in";
        return document.querySelector("dialog[open] .replacement-key");
      }, "The replacement key did not become available");
      await heading("Save the new recovery key");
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
              text(item) === "The new recovery key is ready to use.",
          ),
        "The new recovery key was not confirmed",
      );
      await fixture("assertSignInCount");
    } else if (
      step === "previous-folder" ||
      step === "local-after-folder" ||
      step === "previous-connection" ||
      step === "local-after-previous"
    ) {
      const scope = state.current.id;
      const previous = await setupStatus(scope);
      await settings();
      if (step === "previous-connection" || step === "previous-folder") {
        const replaced = step === "previous-folder";
        await mark(
          replaced ? "review-replaced-folder" : "review-unavailable-connection",
        );
        if (
          previous.status !== "previousUnavailable" ||
          previous.previous?.reason !==
            (replaced ? "folderChanged" : "serviceChanged") ||
          (replaced && !previous.previous.folderCheck) ||
          button("Continue setup") ||
          (await runtimeStatus(scope)).status
        )
          throw new Error("The previous connection did not remain inactive");
        await heading("Previous synchronization unavailable");
        await click("Keep working locally");
        await heading("Use this workspace locally?");
        await click("Cancel", document.querySelector("dialog[open]"));
        const unchanged = await setupStatus(scope);
        if (
          unchanged.status !== "previousUnavailable" ||
          unchanged.previous?.bindingId !== previous.previous.bindingId ||
          unchanged.previous?.folderCheck !== previous.previous.folderCheck
        )
          throw new Error("Cancelling changed the workspace connection");
        await mark("confirm-local-use-with-service-offline");
        await click("Keep working locally");
        await heading("Use this workspace locally?");
        await click(
          "Keep working locally",
          document.querySelector("dialog[open]"),
        );
      } else {
        await mark("reopen-local-workspace-with-original-service");
        if (previous.status !== "localAfterPrevious")
          throw new Error("The workspace did not retain its local choice");
      }
      await wait(
        async () =>
          (await setupStatus(scope)).status === "localAfterPrevious" &&
          !(await runtimeStatus(scope)).status &&
          button("Set up synchronization again"),
        "Local mode did not settle",
      );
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
      await mark("review-online-copy-after-process-restart");
      await onlineCopy();
      const email = await fixture("email");
      await wait(
        () =>
          document.querySelector(".sync-status-card bdi")?.textContent ===
          email,
        "The status card did not show the linked account",
      );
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
        if (
          (await window.syncSmokePair.authorization(args, "receiver")) === false
        )
          return;
      } else {
        await window.syncSmokePair.receiver({
          ...args,
          resumed: step === "receiver-resume",
        });
        return;
      }
    } else {
      await mark("pilot");
      const pilotEnabled = await invoke("sync_pilot_preference");
      const reusesPreference =
        step === "repeat-restore" ||
        step === "resume-restore" ||
        (step === "copy-deletion" &&
          (await fixture("deletionPhase")) === "copy-deletion-reopen");
      if (reusesPreference) {
        if (pilotEnabled !== true)
          throw new Error("The reopened profile did not retain its preference");
      } else if (step === "restore") {
        if (pilotEnabled !== false)
          throw new Error("New device already opted in");
        await waitForChooser();
        await click("Application actions");
        await wait(
          () => button("Experimental Features"),
          "Missing pilot setting",
        );
        if (button("Situate account"))
          throw new Error("Account available before opt-in");
        await click("Experimental Features");
        await heading("Experimental Features");
        for (const enabled of [true, false, true]) {
          await click(
            enabled ? "Enable on this device" : "Disable on this device",
          );
          await wait(
            async () =>
              button(
                enabled ? "Disable on this device" : "Enable on this device",
              ) && (await invoke("sync_pilot_preference")) === enabled,
            "The saved device preference did not match the chooser",
          );
        }
        await click("Close", document.querySelector("dialog[open]"));
      } else if (
        pilotEnabled !== false ||
        (await invoke("sync_pilot_preference", { enabled: true })) !== true
      ) {
        throw new Error("Pilot was not explicitly enabled");
      }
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
        await heading("Sync is off on this device");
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
        const uploadStart = window.syncSmokeAging && performance.now();
        await verifyPublication(state.current.id, dialog, async () => {
          await click("Start upload", dialog);
          checkpoint = "publication";
          await invoke("smoke_progress", {
            stage: `sync-publication-form-${submission}`,
          });
        });
        if (window.syncSmokeAging)
          await mark(
            `aging-first-sync-${Math.round(performance.now() - uploadStart)}`,
          );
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
          observeSyncIpc,
        });
        return;
      } else {
        const original = await openCatalog();
        if (step === "repeat-restore") {
          await mark("download-separate-workspace");
          await selectCatalogCopy(true);
          await download("Second garden");
          return;
        }
        if (step === "resume-restore") {
          const copy = await fixture("restoreCopy");
          await mark("reuse-workspace-access-after-restart");
          const selected = await selectCatalogCopy(true);
          if (selected.copy !== copy.replaceAll("-", ""))
            throw new Error(
              "The selected workspace is not the previously authorized copy",
            );
          if (button("Send device request") || button("Use recovery key"))
            throw new Error(
              "Restore offered approval for an already authorized workspace",
            );
          await wait(
            () =>
              document.querySelector(".restore input")?.value === selected.name,
            "The default folder name does not identify the selected copy",
          );
          await fixture("assertSignInCount");
          await download(undefined, true);
          return;
        }
        const { copy: displayed, name: displayedName } =
          await selectCatalogCopy();
        if (step === "restore") {
          await mark("restore-verify-original-copy");
          if (displayedName !== "Garden")
            throw new Error(
              "The locked copy did not show the source workspace name",
            );
          if (displayed !== original)
            throw new Error(
              "The original account catalog changed after switching accounts",
            );
        }
        if (step === "restart-restore") {
          await mark("restart-restore-successor");
          const expected = (await fixture("restartCopy")).replaceAll("-", "");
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
        if (step === "restore") {
          await heading("Choose where to save this workspace");
          const { known, open } = await invoke("workspace_snapshot");
          if (known.length || open.length)
            throw new Error(
              "Authorizing the copy registered or opened a workspace",
            );
          await fixture("rememberRestoreCopy", displayed);
          await mark("authorized-copy-before-process-restart");
          await invoke("finish_smoke_test", { error: null });
        } else await download("Restored garden");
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
