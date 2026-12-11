window.syncSmokeDeletion = async ({
  step,
  mark,
  heading,
  button,
  click,
  fill,
  fixture,
  signIn,
  download,
}) => {
  const { invoke, wait } = window.nativeSmokeWait;
  const accountDeletion = step === "account-deletion";
  const title = accountDeletion
    ? "Delete Situate account?"
    : "Delete synced copy?";
  const action = accountDeletion ? "Delete account" : "Delete synced copy";
  const deleted =
    "Synced copy deleted. Local files and changes stay on their devices.";
  const reopening =
    !accountDeletion &&
    (await fixture("deletionPhase")) === "copy-deletion-reopen";
  const openDialog = () => document.querySelector("dialog[open]");
  const chooser = () => document.querySelector(".sync-chooser");
  const management = () => document.querySelector(".sync-management");
  const shows = (selector, label) =>
    [...document.querySelectorAll(selector)].some(
      (element) =>
        element.getClientRects().length && element.textContent.trim() === label,
    );
  const check = (condition) => {
    if (!condition) throw new Error("Deletion observation did not match");
  };
  const noActionError = (probe) => () => {
    if (document.querySelector("dialog.error-dialog[open]"))
      throw new Error("Deletion did not report success");
    return probe();
  };
  const enabled = (label, root) => {
    const control = root && button(label, root);
    return control && !control.disabled && control;
  };
  const ready = async (stage, probe) => {
    await mark(stage);
    return wait(noActionError(probe), "Deletion surface did not settle");
  };
  const uuid =
    /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/u;
  const email = await fixture("email");
  let discardFor;
  let discarded;
  let destructiveRequests = 0;
  if (!accountDeletion) {
    const ipc = window.__TAURI_INTERNALS__;
    const send = window.fetch;
    const managementUrl = ipc.convertFileSrc("sync_chooser_management", "ipc");
    const workspaceUrl = ipc.convertFileSrc("workspace_sync_management", "ipc");
    window.fetch = async (url, options) => {
      if (url !== managementUrl && url !== workspaceUrl)
        return send.call(window, url, options);
      const envelope = JSON.parse(options.body).request;
      const request = envelope.request ?? envelope;
      if (["confirmDeletion", "retryOriginal"].includes(request.action))
        destructiveRequests++;
      const drop =
        discardFor &&
        url === managementUrl &&
        envelope.action === "manage" &&
        envelope.copyId === discardFor.copy &&
        envelope.owner.account === discardFor.account &&
        envelope.owner.device === discardFor.device &&
        request.action === "confirmDeletion";
      if (drop) discardFor = undefined;
      const response = await send.call(window, url, options);
      if (!drop || response.headers.get("Tauri-Response") !== "ok")
        return response;
      const reply = await response.clone().json();
      if (
        reply.kind !== "resolved" ||
        reply.outcome.kind !== "committed" ||
        reply.operation.intent.kind !== "delete"
      )
        return response;
      discarded = reply.operation.id;
      // Reject the invoke without triggering Tauri's IPC transport fallback and resubmission.
      return Response.json("unconfirmed", {
        headers: { "Tauri-Response": "error" },
      });
    };
  }
  const catalog = async (owner) => {
    const reply = await invoke("sync_chooser_management", {
      request: { action: "catalog", email, owner },
    }).catch(async (failure) => {
      await mark(
        failure === "busy"
          ? "deletion-catalog-busy"
          : "deletion-catalog-read-failed",
      );
      throw new Error("Could not observe the deletion catalog");
    });
    check(
      reply.kind === "catalog" &&
        uuid.test(reply.owner.account) &&
        uuid.test(reply.owner.device) &&
        reply.next === null,
    );
    if (owner)
      check(
        reply.owner.account === owner.account &&
          reply.owner.device === owner.device,
      );
    return reply;
  };

  const checkRecovered = async ({ account, device, copy, operationId }) => {
    const reply = await invoke("sync_chooser_management", {
      request: { action: "checkDeletion", email, owner: { account, device } },
    });
    check(
      reply.kind === "deletion" &&
        reply.copyId === copy &&
        reply.outcome.kind === "resolved" &&
        reply.outcome.outcome.kind === "committed" &&
        reply.outcome.operation.intent.kind === "delete" &&
        JSON.stringify(reply.outcome.operation.id) ===
          JSON.stringify(operationId),
    );
    await fixture("checkDeletionJournal");
  };
  const checkUnavailable = async ({ account, device, copy }) => {
    await mark("deletion-copy-unavailable");
    check((await catalog({ account, device })).copies.length === 0);
    await fixture(
      "checkMemberDenied",
      JSON.stringify({ account, device, copy }),
    );
    await mark("deletion-folder-unchanged");
    await fixture("checkDeletionFolder");
  };

  await mark("deletion-chooser");
  await wait(() => {
    document.querySelector(".unfolding-place button.skip")?.click();
    return document.querySelector(".workspace-entry");
  }, "Workspace chooser did not open");
  await click("Application actions");
  if (accountDeletion) {
    await click("Situate account");
    await signIn(false, { advance: false });
  } else {
    await click("Synchronization");
    await heading("Synchronization");
    if (!reopening) {
      await click("Sign in to Situate");
      await signIn(false);
    }
    await heading("Synced workspaces");
    // The chooser renders its list before the pending-deletion check completes.
    await ready("deletion-sign-in-settled", () =>
      enabled("Choose a sign-in", chooser()),
    );
  }
  const workspaceName = /^[A-Za-z]+ [A-Za-z]+ [A-Za-z]+$/u;
  const displayName = (root) =>
    root?.querySelector(".sync-identity-name")?.textContent.trim();
  if (reopening) {
    await mark("deletion-reopen-original-journal");
    const original = JSON.parse(await fixture("checkDeletionJournal"));
    const recovery = () =>
      [...chooser().querySelectorAll("section")].find(
        (section) =>
          section.querySelector("h3")?.textContent.trim() ===
          "Last deletion request",
      );
    await ready(
      "deletion-reopened-receipt",
      () =>
        enabled("Done", recovery()) &&
        shows(".sync-chooser p", "No synced workspaces for this account."),
    );
    check(workspaceName.test(displayName(recovery())));
    check(
      recovery().querySelector('[role="status"]')?.textContent.trim() ===
        deleted,
    );
    check(!button(action) && !button("Retry the change"));
    await checkRecovered(original);
    await checkUnavailable(original);
    await click("Done", recovery());
    await ready(
      "deletion-reopened-receipt-acknowledged",
      () => enabled("Choose a sign-in", chooser()) && !recovery(),
    );
    const reply = await invoke("sync_chooser_management", {
      request: {
        action: "checkDeletion",
        email,
        owner: { account: original.account, device: original.device },
      },
    });
    check(reply.kind === "noPendingDeletion");
    await fixture("checkDeletionFolder");
    check(destructiveRequests === 0);
    const workspace = await invoke("workspace_snapshot");
    check(workspace.ready && !workspace.current && workspace.open.length === 0);
    return;
  }
  await mark("deletion-catalog-before");
  const { owner, copies } = await catalog();
  check(copies.length === 1 && uuid.test(copies[0]));
  const [copy] = copies;
  let copyName;

  if (accountDeletion) {
    await click(action, openDialog());
    await heading(title);
    await wait(
      noActionError(() => {
        const entries = openDialog()?.querySelectorAll(
          ".affected-workspaces li",
        );
        if (!entries?.length) return false;
        check(
          entries.length === 1 &&
            workspaceName.test(displayName(entries[0])) &&
            !entries[0].textContent.includes(copy),
        );
        check(
          openDialog().querySelector("strong")?.textContent.trim() === email,
        );
        return true;
      }),
      "Expected the selected account and its published copy in the review",
    );
  } else {
    const openConfirmation = async ({ locked = false } = {}) => {
      check(!button(action));
      const selected = await ready("deletion-copy-selection-ready", () =>
        enabled("Manage", document.querySelector(".sync-chooser-copies")),
      );
      const selectedName = displayName(selected.closest("li"));
      check(
        workspaceName.test(selectedName) &&
          (!copyName || copyName === selectedName),
      );
      copyName = selectedName;
      selected.click();
      await heading("Synced copy");
      if (locked) {
        const devices = await ready("devices-without-an-unlocked-copy", () => {
          const entries = Array.from(
            management()?.querySelectorAll(".sync-management-devices li") ?? [],
          );
          return entries.length && entries;
        });
        const receiver = await invoke("workspace_snapshot");
        check(
          receiver.ready &&
            !receiver.current &&
            !receiver.open.length &&
            !receiver.known.length,
        );
        check(
          devices.length === 1 &&
            !devices[0].querySelector(".sync-identity-detail"),
        );
        await mark("revoke-access-without-an-unlocked-copy");
        await click("Remove access", devices[0]);
        await heading("Remove device access?");
        await click("Remove access", openDialog());
        await ready("acknowledge-fence-without-a-copy", () =>
          enabled("Done", management()),
        );
        await click("Done", management());
        await ready("reload-device-access-after-fence", () =>
          enabled("Reload devices", management()),
        );
        await click("Reload devices", management());
        await ready("revoked-device-is-not-listed", () =>
          shows(
            ".sync-management p",
            "No devices have sync access to this workspace.",
          ),
        );
        check((await invoke("workspace_snapshot")).known.length === 0);
      }
      await click(action);
      await heading(title);
      check(openDialog()?.textContent.includes(copyName));
    };
    await openConfirmation({ locked: true });
    await mark("download-before-requesting-copy-deletion");
    await click("Download a copy first", openDialog());
    await heading("Unlock this workspace");
    check(
      displayName(document.querySelector(".restore-selection")) === copyName,
    );
    await click("Use recovery key");
    await fill('.restore input[type="password"]', await fixture("readKey"));
    await click("Unlock");
    await download("Preserved garden");
    await wait(
      async () => {
        const snapshot = await invoke("workspace_snapshot");
        return (
          snapshot.ready &&
          snapshot.open.length === 0 &&
          snapshot.known.length === 1 &&
          snapshot.known[0].name === "Preserved garden"
        );
      },
      "The downloaded workspace did not close",
      { timeout: 60000 },
    );
    await invoke("smoke_window_state", { focus: true });
    await click("Application actions");
    await click("Synchronization");
    await heading("Synced workspaces");
    await ready("deletion-returned-with-saved-account", () =>
      enabled("Choose a sign-in", chooser()),
    );
    await openConfirmation();
    await mark("deletion-downloaded-folder-baseline");
    await fixture("rememberDeletionFolder");
    await fixture("checkMemberAccess", JSON.stringify({ ...owner, copy }));
  }
  check(!button(action, openDialog()));
  await mark("deletion-mail-cooldown");
  // Sign-in and management share a 60-second send interval at the service.
  await new Promise((resolve) => {
    setTimeout(resolve, 61_000);
  });
  await click("Continue to verification", openDialog());
  await mark("deletion-verify-code");
  await heading(
    accountDeletion ? "Verify account deletion" : "Verify synced copy deletion",
  );
  await fill(
    'dialog[open] input[autocomplete="one-time-code"]',
    await fixture("deletionCode"),
  );
  await click("Verify code", openDialog());
  if (accountDeletion) await heading(title);
  else
    await ready("deletion-final-confirmation-ready", () =>
      enabled(action, openDialog()),
    );

  await mark("deletion-verified-not-confirmed");
  const before = await catalog(owner);
  check(before.copies.length === 1 && before.copies[0] === copy);
  if (!accountDeletion) {
    check(openDialog()?.textContent.includes(copyName));
    discardFor = { ...owner, copy };
  }
  await click(action, openDialog());
  await mark("deletion-confirmed");
  if (accountDeletion) {
    await wait(
      noActionError(() => !openDialog()),
      "Account deletion was not acknowledged",
    );
    const session = await invoke("sync_account", {
      request: { action: "session", email },
    });
    check(session.kind === "session" && session.hasSavedSession === false);
  } else {
    await mark("deletion-lost-receipt-error");
    const error = await wait(
      () => document.querySelector("dialog.error-dialog[open]"),
      "The lost deletion result did not report an error",
    );
    check(
      error.textContent.includes(
        "Couldn’t confirm the change. Check the outcome before trying again.",
      ),
    );
    check(!shows('.sync-management [role="status"]', deleted));
    const original = JSON.parse(await fixture("rememberDeletionJournal"));
    check(
      original.account === owner.account &&
        original.device === owner.device &&
        original.copy === copy,
    );
    check(
      discarded &&
        JSON.stringify(discarded) === JSON.stringify(original.operationId),
    );
    await mark("deletion-committed-reply-dropped");
    await click("Dismiss", error);
    check(!button(action) && !button("Retry the change"));
    await click("Check outcome", management());
    await ready(
      "deletion-receipt-recovered-before-restart",
      () =>
        enabled("Done", management()) &&
        shows('.sync-management [role="status"]', deleted),
    );
    await checkRecovered(original);
    await checkUnavailable(original);
    check(destructiveRequests === 1);
  }
  const workspace = await invoke("workspace_snapshot");
  check(workspace.ready && !workspace.current && workspace.open.length === 0);
  await mark("deletion-observed-in-chooser");
};
