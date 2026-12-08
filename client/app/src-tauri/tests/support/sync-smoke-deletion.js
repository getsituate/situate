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

  await mark("deletion-chooser");
  await wait(() => {
    document.querySelector(".unfolding-place button.skip")?.click();
    return document.querySelector(".workspace-entry");
  }, "Workspace chooser did not open");
  await click("Application actions");
  if (accountDeletion) {
    await click("Sign in to Situate");
    await signIn(false, { advance: false });
  } else {
    await click("Synchronization");
    await heading("Synchronization");
    await click("Sign in to Situate");
    await signIn(false);
    await heading("Synced workspaces");
    // The chooser renders its list before the pending-deletion check completes.
    await ready("deletion-sign-in-settled", () =>
      enabled("Choose a sign-in", chooser()),
    );
  }
  await mark("deletion-catalog-before");
  const { owner, copies } = await catalog();
  check(copies.length === 1 && uuid.test(copies[0]));
  const [copy] = copies;

  if (accountDeletion) {
    await click(action, openDialog());
    await heading(title);
    const reference = copy.replaceAll("-", "");
    await wait(
      noActionError(() => {
        const entries = openDialog()?.querySelectorAll(
          ".affected-workspaces li",
        );
        if (!entries?.length) return false;
        check(
          entries.length === 1 &&
            entries[0].title.replace(/\s/gu, "") === reference,
        );
        check(
          openDialog().querySelector("strong")?.textContent.trim() === email,
        );
        return true;
      }),
      "Expected the selected account and its published copy in the review",
    );
  } else {
    const openConfirmation = async () => {
      check(!button(action));
      const selected = await ready("deletion-copy-selection-ready", () =>
        enabled(`Copy ${copy}`, document.querySelector(".sync-chooser-copies")),
      );
      selected.click();
      await heading("Synced copy");
      await click(action);
      await heading(title);
      check(openDialog()?.textContent.includes(`Copy ${copy}`));
    };
    await openConfirmation();
    await mark("download-before-requesting-copy-deletion");
    await click("Download a copy first", openDialog());
    await heading("Unlock this workspace");
    check(
      document
        .querySelector(".restore > p > code")
        ?.textContent.replace(/\s/gu, "") === copy.replaceAll("-", ""),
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
  if (!accountDeletion)
    check(openDialog()?.textContent.includes(`Copy ${copy}`));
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
    await ready(
      "deletion-receipt-ready",
      () =>
        enabled("Done", management()) &&
        shows(
          '.sync-management [role="status"]',
          "Synced copy deleted. Local files and changes stay on their devices.",
        ),
    );
    await click("Done", management());
    await ready(
      "deletion-receipt-acknowledged",
      () => management() && !button("Done", management()),
    );
    await click("Back to synced copies");
    await ready(
      "deletion-catalog-returned",
      () =>
        enabled("Choose a sign-in", chooser()) &&
        shows(".sync-chooser p", "No synced copies found for this account."),
    );
    check(!shows(".sync-chooser h3", "Last deletion request"));
    await mark("deletion-catalog-after");
    const after = await catalog(owner);
    check(after.copies.length === 0);
  }
  const workspace = await invoke("workspace_snapshot");
  check(workspace.ready && !workspace.current && workspace.open.length === 0);
  await mark("deletion-observed-in-chooser");
};
