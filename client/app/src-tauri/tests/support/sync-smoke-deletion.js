window.syncSmokeDeletion = async ({
  step,
  mark,
  heading,
  button,
  click,
  fill,
  fixture,
  signIn,
}) => {
  const { invoke, wait } = window.nativeSmokeWait;
  const accountDeletion = step === "account-deletion";
  const title = accountDeletion
    ? "Delete Situate account?"
    : "Delete synced copy?";
  const action = accountDeletion ? "Delete account" : "Delete synced copy";
  const openDialog = () => document.querySelector("dialog[open]");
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
  const uuid =
    /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/u;
  const email = await fixture("email");
  const catalog = async (owner) => {
    const reply = await invoke("sync_chooser_management", {
      request: { action: "catalog", email, owner },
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
    await signIn(false, false, { advance: false });
  } else {
    await click("Synchronization");
    await heading("Synchronization");
    await click("Sign in to Situate");
    await signIn(false);
    await heading("Synced workspaces");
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
    check(!button(action));
    const selected = await wait(
      () =>
        button(
          `Copy ${copy}`,
          document.querySelector(".sync-chooser-copies") ?? document,
        ),
      "The published copy was not offered by exact reference",
    );
    selected.click();
    await heading("Synced copy");
    await click(action);
    await heading(title);
    check(openDialog()?.textContent.includes(`Copy ${copy}`));
  }
  check(!button(action, openDialog()));
  await mark("deletion-mail-cooldown");
  // Sign-in and management share a 60-second send interval at the service.
  await new Promise((resolve) => setTimeout(resolve, 61_000));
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
  await heading(title);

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
    await wait(
      noActionError(() =>
        shows(
          '.sync-chooser [role="status"]',
          "Synced copy deleted. Local files and changes stay on their devices.",
        ),
      ),
      "Scoped copy deletion was not confirmed",
    );
    const after = await catalog(owner);
    check(after.copies.length === 0);
    await click("Done", document.querySelector(".sync-management"));
    await wait(
      noActionError(() => !button("Done")),
      "Deletion receipt was not acknowledged",
    );
    await click("Back to synced copies");
    await wait(
      noActionError(() =>
        shows(".sync-chooser p", "No synced copies found for this account."),
      ),
      "Empty catalog was not displayed after deleting the selected copy",
    );
  }
  const workspace = await invoke("workspace_snapshot");
  check(workspace.ready && !workspace.current && workspace.open.length === 0);
  await mark("deletion-observed-in-chooser");
};
