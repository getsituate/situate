window.syncSmokePair = (() => {
  const { invoke, wait } = window.nativeSmokeWait;
  const seed = "The garden gate opens at ten.\n";
  // Cheap to generate, but large enough after compression to cut the payload stream.
  const addition = (() => {
    let state = 0xa97b8c31;
    return (
      "First frost · 水\n" +
      Array.from({ length: 4096 }, () => {
        const row = Array.from({ length: 8 }, () => {
          state ^= state << 13;
          state ^= state >>> 17;
          state ^= state << 5;
          return (state >>> 0).toString(16).padStart(8, "0");
        });
        return `${row.join("")}\n`;
      }).join("")
    );
  })();
  const newPath = "greenhouse/soil.txt";
  const nested = "Seedlings · 水\n";
  const publisherEdit = "The garden gate opens at noon.\n";
  const receiverEdit = "The garden gate opens at dawn.\n";
  const conflictCopy = "gate (Conflict copy).md";
  const afterResolution = "A new note after the conflict.\n";
  const afterStop =
    "This note stays on the publishing device and synced copy.\n";
  const require = (condition) => {
    if (!condition)
      throw new Error("Synchronization observation did not match");
  };
  const wire = (fixture) => {
    const request = async (field, value) => {
      const reply = await fixture(`pair-${field}`, value);
      require(reply !== "!");
      return reply;
    };
    return {
      request,
      publish: (field, value = "1") => request(field, value),
      take: (field, timeout = 60000) =>
        wait(() => request(field), "Other client did not reach rendezvous", {
          timeout,
          interval: 200,
        }),
    };
  };
  const compact = (value) => value.replace(/[-\s]/gu, "");
  const displayed = (selector, root = document) => {
    const node = root.querySelector(selector);
    return node?.getClientRects().length && node.textContent.trim();
  };
  const reference = (label, root = document) => {
    const term = [...root.querySelectorAll(".pairing-references dt")].find(
      (element) =>
        element.textContent.trim() === label && element.getClientRects().length,
    );
    return term && displayed("code", term.nextElementSibling);
  };
  const compare = async (channel, root = document) => {
    const code = await wait(
      () => displayed(".pairing-code", root),
      "Verification code not visible",
    );
    await channel.publish("code", code);
    require((await channel.take("matched")) === "yes");
  };
  const runtime =
    (scope) =>
    async (action = "status") => {
      const reply = await invoke("workspace_sync_runtime", {
        scope,
        request: { action },
      });
      require(reply.scope === scope && reply.status);
      return reply.status;
    };
  const quiet = (sync, test = () => true) =>
    wait(
      async () => {
        const status = await sync();
        return (
          status.phase === "quiet" &&
          !status.knownPending &&
          test(status) &&
          status
        );
      },
      "Synchronization did not settle",
      { timeout: 60000, interval: 150 },
    );
  const file = (scope, operation, path, text) =>
    invoke("files_request", {
      request: { workspaceId: scope, operation, path, text },
    });
  const read = async (scope, path, expected) => {
    const reply = await file(scope, "read", path);
    require(reply.status === "ok" && reply.document.version.text === expected);
  };
  const edit = async (scope, path, text) => {
    const existing = await file(scope, "read", path);
    require(existing.status === "ok");
    const reply = await invoke("files_request", {
      request: {
        workspaceId: scope,
        operation: "save",
        path,
        text,
        base: existing.document.version,
      },
    });
    require(reply.status === "saved");
  };
  const checkConflict = async (scope) => {
    await read(scope, "gate.md", receiverEdit);
    await read(scope, conflictCopy, publisherEdit);
    const reply = await invoke("workspace_sync_runtime", {
      scope,
      request: { action: "status" },
    });
    require(reply.scope === scope && reply.preservedFiles?.length === 1);
    require(
      reply.preservedFiles[0].primary === "gate.md" &&
        reply.preservedFiles[0].copy === conflictCopy,
    );
  };
  const capture = async (scope, path) => {
    const result = await file(scope, "captureReference", path);
    require(
      result.status === "ok" &&
        result.reference.kind === "live" &&
        result.reference.path === path &&
        /^[0-9a-f]{40}$/u.test(result.reference.anchorRevision),
    );
    return result.reference;
  };
  const directoryRevision = async (scope) =>
    (await capture(scope, newPath)).anchorRevision;
  const resolve = async (scope, reference, path, text) => {
    const reply = await invoke("files_request", {
      request: { workspaceId: scope, operation: "resolveReference", reference },
    });
    require(
      reply.status === "ok" &&
        reply.document.path === path &&
        reply.document.version.text === text,
    );
  };
  const publishFile = async (scope, path, contents) => {
    const sync = runtime(scope);
    const before = await quiet(sync);
    require((await file(scope, "create", path, contents)).status === "saved");
    await sync("syncNow");
    await quiet(
      sync,
      (status) => status.lastIntegratedAt > (before.lastIntegratedAt ?? 0),
    );
  };
  const visible = (element) =>
    element.getClientRects().length && !element.closest("[inert]");
  const settingsTime = () => {
    const element = [
      ...document.querySelectorAll(".settings-view .sync-time time"),
    ].find(visible);
    return {
      rendered: !!element,
      datetime: element?.getAttribute("datetime") ?? null,
    };
  };
  const time = () => settingsTime().datetime;
  const expectedTime = (at) =>
    at === null ? null : new Date(at).toISOString();
  const exchangePhases = [
    "checking",
    "quiet",
    "paused",
    "signInRequired",
    "reconciliationRequired",
    "pending",
    "unavailable",
  ];
  const phaseOf = (status) =>
    exchangePhases.includes(status?.phase) ? status.phase : "no-observed-phase";
  const pausedLabel = "Sync stopped on this device";
  const linkedLabel = "Linked to a synced copy";
  const pendingSetupLabel = "Setup incomplete";

  function stoppedSurface() {
    const texts = (selector) =>
      [...document.querySelectorAll(selector)]
        .filter(visible)
        .map((element) => element.textContent.trim());
    const headings = texts(".settings-view .settings-group h3");
    const footer = [
      ...document.querySelectorAll('button[aria-label^="Synchronization: "]'),
    ]
      .find(visible)
      ?.getAttribute("aria-label")
      ?.slice("Synchronization: ".length);
    return {
      settings: texts(".settings-view .settings-page-heading h2").includes(
        "Synchronization",
      ),
      pausedHeading: headings.includes(pausedLabel),
      linkedHeading: headings.includes(linkedLabel),
      pendingSetupHeading: headings.includes(pendingSetupLabel),
      footer: footer !== undefined,
      pausedFooter: footer === pausedLabel,
      linkedFooter: footer === linkedLabel,
      pendingSetupFooter: footer === pendingSetupLabel,
    };
  }

  async function checkStoppedReopen({
    status,
    binding,
    readSurface,
    heading,
    report,
  }) {
    const trace = (category) => report(category).catch(() => {});
    let lastSurface;
    const observeSurface = async () => {
      const surface = readSurface();
      const section = surface.pausedHeading
        ? "paused"
        : surface.linkedHeading
          ? "linked"
          : surface.pendingSetupHeading
            ? "setup-pending"
            : "other";
      const footer = surface.pausedFooter
        ? "paused"
        : surface.linkedFooter
          ? "linked"
          : surface.pendingSetupFooter
            ? "setup-pending"
            : surface.footer
              ? "other"
              : "absent";
      const category = `settings-${surface.settings === true}-section-${section}-footer-${footer}`;
      if (category !== lastSurface) {
        lastSurface = category;
        await trace(category);
      }
    };
    const bindingMatches = status.bindingId === binding;
    await trace(
      `native-${phaseOf(status)}-binding-matches-${bindingMatches}-has-check-${Number.isSafeInteger(status.checkId)}`,
    );
    require(bindingMatches);
    await observeSurface();
    try {
      await heading(pausedLabel);
    } finally {
      await observeSurface();
    }
  }

  async function reopenBaseline({ sync, mark, readTime, report }) {
    await mark("linked-baseline-native");
    let lastStatus;
    let baseline;
    try {
      baseline = await quiet(async () => {
        lastStatus = await sync();
        return lastStatus;
      });
    } finally {
      const phase = phaseOf(lastStatus);
      const pending = lastStatus?.knownPending === true;
      const hasTime =
        Number.isSafeInteger(lastStatus?.lastIntegratedAt) &&
        lastStatus.lastIntegratedAt > 0;
      await report(
        `native-${phase}-pending-${pending}-has-time-${hasTime}`,
      ).catch(() => {});
    }

    await mark("linked-baseline-settings-time");
    let rendered = false;
    let matches = false;
    try {
      await wait(() => {
        const settings = readTime();
        rendered = settings.rendered === true;
        matches = settings.datetime === expectedTime(baseline.lastIntegratedAt);
        return matches;
      }, "Unexpected initial last-synced time");
    } finally {
      await report(
        `settings-time-rendered-${rendered}-matches-${matches}`,
      ).catch(() => {});
    }
    return baseline;
  }

  async function publisher({ state, mark, heading, click, fixture, signIn }) {
    const scope = state.current.id;
    const channel = wire(fixture);
    await mark("approver-references");
    await heading("Pairing references");
    const copy = compact(reference("Workspace reference"));
    const device = compact(reference("Device reference"));
    await channel.publish("references", `${copy}:${device}`);
    const [requester, request] = (await channel.take("offer", 125000)).split(
      ":",
    );

    await mark("approver-select-request");
    await click("Review device requests");
    await signIn(false, true);
    await heading("Device requests");
    const group = (value) => value.match(/.{4}/gu).join(" ");
    const candidate = await wait(
      () =>
        [...document.querySelectorAll(".pairing-requests button")].find(
          (button) =>
            button.getAttribute("aria-label") ===
            `Review device ${group(requester.slice(-8))}, request ${group(request.slice(-8))}`,
        ),
      "Matching device request not listed",
    );
    candidate.click();
    await heading("Approve device access");
    const dialog = document.querySelector("dialog[open]");
    require(compact(reference("Device reference", dialog)) === requester);
    require(compact(reference("Request reference", dialog)) === request);
    await mark("approver-compare");
    await compare(channel, dialog);
    await click("Approve: codes match", dialog);
    await wait(
      () =>
        displayed("dialog[open] [role=status]") ===
        "Approval sent. Finish connecting on the other device.",
      "Approval not sent",
    );
    await click("Close", dialog);

    await mark("publish-following-change");
    await channel.take("offline");
    await publishFile(scope, "frost.md", addition);
    await channel.publish("following");

    await mark("publish-new-directory");
    await channel.take("directoryReady");
    const sync = runtime(scope);
    const before = await quiet(sync);
    const copied = await invoke("files_request", {
      request: {
        workspaceId: scope,
        operation: "copy",
        path: "seed-bed",
        destination: "greenhouse",
      },
    });
    require(copied.status === "ok");
    const revision = await directoryRevision(scope);
    await sync("syncNow");
    await quiet(
      sync,
      (status) => status.lastIntegratedAt > (before.lastIntegratedAt ?? 0),
    );
    await channel.publish("directory", revision);

    await mark("publish-conflicting-edit");
    await channel.take("receiverEdited");
    const beforeConflict = await quiet(sync);
    await edit(scope, "gate.md", publisherEdit);
    const publisherAnchor = await capture(scope, "gate.md");
    await sync("syncNow");
    const ownEdit = await quiet(
      sync,
      (status) => status.lastIntegratedAt > beforeConflict.lastIntegratedAt,
    );
    await channel.publish("publisherEdited");
    await channel.take("resolutionSent");
    await mark("adopt-conflict-copy");
    await sync("syncNow");
    await quiet(
      sync,
      (status) => status.lastIntegratedAt > ownEdit.lastIntegratedAt,
    );
    await checkConflict(scope);
    await resolve(scope, publisherAnchor, conflictCopy, publisherEdit);
    await publishFile(scope, "continued.md", afterResolution);
    await channel.publish("continued");

    await mark("publish-after-peer-stops");
    await channel.take("stopped");
    await publishFile(scope, "pruning.md", afterStop);
    await channel.publish("last");
  }

  async function chooser({
    mark,
    heading,
    click,
    fixture,
    openCatalog,
    download,
  }) {
    const channel = wire(fixture);
    await mark("await-publisher-references");
    const [copy, device] = (await channel.take("references", 75000)).split(":");
    // The same address cannot request another sign-in code for 60 seconds.
    await new Promise((resolve) => {
      setTimeout(resolve, 61000);
    });
    await openCatalog();
    const catalogCopy = await wait(
      () =>
        [...document.querySelectorAll(".restore-catalog li")].find(
          (row) =>
            compact(row.querySelector("span").textContent) === copy.slice(-8),
        ),
      "No copy with the published reference",
    );
    catalogCopy.querySelector("button").click();
    await heading("Unlock this workspace");
    require(compact(displayed(".restore > p > code")) === copy);
    await click("Choose a device reference");
    const approver = await wait(
      () =>
        [...document.querySelectorAll('dialog[open] [role="option"]')].find(
          (option) => compact(option.textContent) === device.slice(-8),
        ),
      "No approving option matched the displayed device reference",
    );
    approver.click();
    await wait(
      () => compact(displayed(".pairing-chooser form p code") || "") === device,
      "Selected approver reference did not match",
    );
    await mark("request-device-access");
    await click("Approve on another device");
    const request = compact(
      await wait(
        () => reference("Request reference"),
        "No request reference displayed",
      ),
    );
    const requester = compact(reference("Device reference"));
    require(requester !== device);
    await channel.publish("offer", `${requester}:${request}`);
    await mark("requester-compare");
    await compare(channel);
    await click("Codes match");
    await download("Paired garden");

    for (const stage of ["binding", "reopenPaused"]) {
      await mark(stage === "binding" ? "reopen-linked" : "reopen-stopped");
      await channel.take(stage, 120000);
      const location = await wait(
        async () => {
          const snapshot = await invoke("workspace_snapshot");
          return (
            snapshot.ready &&
            snapshot.open.length === 0 &&
            snapshot.known.length === 1 &&
            snapshot.known[0]
          );
        },
        "Closed workspace was not retained",
        { timeout: 30000, interval: 100 },
      );
      require(location.name === "Paired garden");
      require(
        await invoke("workspace_action", { action: "open", id: location.id }),
      );
    }
  }

  async function receiver({ state, mark, settings, heading, click, fixture }) {
    const { id: scope } = state.current;
    const channel = wire(fixture);
    const sync = runtime(scope);
    const close = () => {
      // Closing destroys this window before the IPC result need reach the WebView.
      void invoke("workspace_action", { action: "close", id: scope }).catch(
        () => {},
      );
    };
    await mark("paired-workspace");
    await settings();
    const link = await invoke("workspace_sync_setup", {
      scope,
      request: { action: "status" },
    });
    require(link.kind === "status" && link.status === "linked");
    const binding = await channel.request("binding");
    if (!binding) {
      const installed = await quiet(sync);
      await read(scope, "gate.md", seed);
      await channel.publish("binding", installed.bindingId);
      close();
      return;
    }
    const reopened = await sync();
    if (await channel.request("reopenPaused")) {
      await mark("stopped-workspace-reopened");
      await checkStoppedReopen({
        status: reopened,
        binding,
        readSurface: stoppedSurface,
        heading,
        report: (category) =>
          invoke(
            "smoke_progress",
            { stage: `sync-stopped-reopen-${category}` },
            { timeout: 1000 },
          ),
      });
      const stopped = await sync("syncNow");
      require(stopped.phase === "paused" && stopped.checkId === null);
      await read(scope, "gate.md", receiverEdit);
      await read(scope, conflictCopy, publisherEdit);
      await read(scope, "continued.md", afterResolution);
      await read(scope, "frost.md", addition);
      await read(scope, newPath, nested);
      await mark("verify-retained-directory-reference");
      const directoryAnchor = {
        ...(await capture(scope, newPath)),
        anchorRevision: await channel.request("directory"),
      };
      await resolve(scope, directoryAnchor, newPath, nested);
      await invoke("finish_smoke_test", { error: null });
      return;
    }

    require(reopened.bindingId === binding);
    await mark("linked-workspace-reopened");
    const baseline = await reopenBaseline({
      sync,
      mark,
      readTime: settingsTime,
      report: (category) =>
        invoke(
          "smoke_progress",
          { stage: `sync-linked-baseline-${category}` },
          { timeout: 1000 },
        ),
    });
    await mark("linked-arm-incomplete-receive");
    await channel.publish("offline");
    await mark("linked-await-following-change");
    await channel.take("following");
    await mark("incomplete-receive");
    await channel.publish("transfer");
    const check = await sync("syncNow");
    require(Number.isSafeInteger(check.checkId));
    await wait(
      async () => {
        const status = await sync();
        require(status.lastIntegratedAt === baseline.lastIntegratedAt);
        return (
          status.checkId === check.checkId &&
          status.phase === "unavailable" &&
          status.knownPending
        );
      },
      "The incomplete receive did not report pending changes",
      { timeout: 45000, interval: 150 },
    );
    await heading("Synchronization unavailable");
    require(time() === expectedTime(baseline.lastIntegratedAt));
    await read(scope, "gate.md", seed);
    await channel.publish("online");
    await mark("verified-add-only-receive");
    await click("Check again");
    const integrated = await quiet(
      sync,
      (status) => status.lastIntegratedAt > (baseline.lastIntegratedAt ?? 0),
    );
    await read(scope, "gate.md", seed);
    await read(scope, "frost.md", addition);
    await wait(
      () => time() === expectedTime(integrated.lastIntegratedAt),
      "Verified integration time not shown",
    );

    await mark("verified-new-directory-receive");
    await channel.publish("directoryReady");
    const revision = await channel.take("directory");
    await sync("syncNow");
    const directoryInstalled = await quiet(
      sync,
      (status) =>
        status.bindingId === binding &&
        status.lastIntegratedAt > integrated.lastIntegratedAt,
    );
    await read(scope, newPath, nested);
    require((await directoryRevision(scope)) === revision);
    await channel.publish("directoryApplied");

    await mark("edit-offline-conflicting-file");
    await channel.publish("conflictOffline");
    await edit(scope, "gate.md", receiverEdit);
    const receiverAnchor = await capture(scope, "gate.md");
    await channel.publish("receiverEdited");
    await channel.take("publisherEdited");
    await channel.publish("conflictOnline");
    await mark("preserve-and-publish-conflict-copy");
    await sync("syncNow");
    const resolved = await quiet(
      sync,
      (status) => status.lastIntegratedAt > directoryInstalled.lastIntegratedAt,
    );
    await checkConflict(scope);
    await resolve(scope, receiverAnchor, "gate.md", receiverEdit);
    await channel.publish("resolutionSent");
    await channel.take("continued");
    await mark("receive-after-conflict");
    await sync("syncNow");
    await quiet(
      sync,
      (status) => status.lastIntegratedAt > resolved.lastIntegratedAt,
    );
    await read(scope, "continued.md", afterResolution);

    await mark("stop-on-receiver");
    await click("Stop syncing on this device");
    await heading("Stop syncing on this device?");
    await click("Stop syncing", document.querySelector("dialog[open]"));
    await heading("Sync stopped on this device");
    require((await sync()).phase === "paused");
    await channel.publish("stopped");
    await channel.take("last");
    require((await sync()).phase === "paused");
    await channel.publish("reopenPaused");
    close();
  }
  return { publisher, chooser, receiver, reopenBaseline, checkStoppedReopen };
})();
