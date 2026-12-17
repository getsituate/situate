window.waitForSyncRestartMail = (signInMailObservedAt) => {
  if (!Number.isFinite(signInMailObservedAt))
    throw new Error("First sign-in email was not observed");
  // The service shares a 60-second per-address interval across sign-in and restart.
  return window.nativeSmokeWait.wait(
    () => performance.now() - signInMailObservedAt >= 61000,
    "Restart email cooldown did not elapse",
    { timeout: 62000, interval: 100 },
  );
};

window.syncSmokeRestart = async ({
  state,
  mark,
  heading,
  click,
  button,
  fill,
  fixture,
  setupStatus,
  signInMailObservedAt,
}) => {
  const { invoke, wait } = window.nativeSmokeWait;
  const { id: scope, display: folder } = state.current;
  const check = (condition) => {
    if (!condition) throw new Error("Restart observation did not match");
  };
  const runtime = async () => {
    const reply = await invoke("workspace_sync_runtime", {
      scope,
      request: { action: "status" },
    });
    check(reply.scope === scope && reply.status?.bindingId);
    return reply.status;
  };
  const binding = async () => (await runtime()).bindingId;
  const references = async () => {
    const reply = await invoke("sync_pairing", {
      request: { action: "references", scope },
    });
    check(reply.kind === "references" && reply.copy && reply.device);
    return reply;
  };
  const openDialog = () => document.querySelector("dialog[open]");
  const currentFolder = (dialog) =>
    dialog?.querySelector(".restart-folder dd")?.textContent.trim();
  const rejected = () => !!document.querySelector("dialog.error-dialog[open]");
  const waitForRestart = (probe, message) =>
    wait(
      () => {
        if (rejected()) throw new Error("Restart did not report success");
        return probe();
      },
      message,
      { timeout: 60000 },
    );

  await mark("restart-initial-quiet");
  const initial = await wait(
    async () => {
      const status = await runtime();
      return (
        status.phase === "quiet" && status.knownPending === false && status
      );
    },
    "Initial synchronization did not settle",
    { timeout: 60000, interval: 150 },
  );
  await mark("restart-original-binding");
  await heading("Connect another device");
  const old = await references();
  const oldBinding = initial.bindingId;
  await mark("restart-review-folder");
  await click("What the recovery key does");
  await click("Restart sync from a local copy");
  await heading("Restart synchronization?");
  check(currentFolder(openDialog()) === folder);
  await click("Continue", openDialog());

  await mark("restart-confirm-key");
  await heading("Save the new recovery key");
  const keyDialog = openDialog();
  check(button("Start upload", keyDialog)?.disabled === true);
  await fixture(
    "saveKey",
    keyDialog.querySelector(".restart-key code")?.textContent.trim(),
  );
  keyDialog.querySelector('[role="checkbox"], input[type=checkbox]').click();
  await click("Start upload", keyDialog);
  await mark("restart-stage-successor");
  await waitForRestart(
    () => !!button("Send restart code"),
    "Successor upload did not finish",
  );
  await mark("restart-email-cooldown");
  await window.waitForSyncRestartMail(signInMailObservedAt);
  await mark("restart-send-code");
  await click("Send restart code");
  await mark("restart-verify-code");
  await heading("Verify this restart");
  await fill(
    'dialog[open] input[autocomplete="one-time-code"]',
    await fixture("restartCode"),
  );
  await click("Verify code", openDialog());
  await heading("Replace the old online copy?");
  const replacement = openDialog();
  check(currentFolder(replacement) === folder);
  check(
    (await binding()) === oldBinding && (await references()).copy === old.copy,
  );

  await click("Replace online copy", replacement);
  await mark("restart-confirmed-replacement");
  await waitForRestart(
    () =>
      [...document.querySelectorAll('.settings-view [role="status"]')].some(
        (element) =>
          element.getClientRects().length &&
          element.textContent.trim() ===
            "Synchronization restarted from this workspace.",
      ),
    "Restart did not confirm replacement",
  );
  const result = await setupStatus(scope);
  check(result.kind === "status" && result.status === "linked");
  const rebound = await references();
  check(rebound.copy !== old.copy && rebound.device === old.device);
  await wait(
    async () => (await binding()) !== oldBinding,
    "The workspace runtime did not rebind",
    { interval: 150 },
  );
  const after = await invoke("workspace_snapshot");
  check(after.current?.id === scope && after.current.display === folder);
  await fixture("saveRestartCopy", rebound.copy);
  await mark("restart-successor-bound");
};
