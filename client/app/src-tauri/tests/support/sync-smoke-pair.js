window.syncSmokePair = (() => {
  const { invoke, wait } = window.nativeSmokeWait;
  const aging = window.syncSmokeAging;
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
  const gate = "gate.md";
  const oneSidedGate =
    "The garden gate opens at noon.\nBeds need mulch.\nSeedlings need shade.\nThe gate closes at six.\n";
  const publisherEdit = oneSidedGate.replace("at noon", "at nine");
  const receiverEdit = oneSidedGate.replace("at six", "at eight");
  const mergedGate = publisherEdit.replace("at six", "at eight");
  const originalTask = "schedule.md";
  const publisherTask = "review-plan.md";
  const hosted = window.syncSmokeHosted;
  const primaryTask = "garden-plan.md";
  const conflictCopy = "garden-plan (Conflict copy).md";
  const originalId = "83901d28-121a-4f08-a0c5-406aad7c7c17";
  const taskText = (title, id = originalId) =>
    `---\nsituate-id: 'cd906f2c-d76e-4927-bb88-8ad0fa2b6101'\nowner: garden\n---\n\n- [ ] ${title} <!-- situate-task-id: ${id} -->\n[Task](situate:${id})\n`;
  const publisherTitle = "Plan spring beds";
  const receiverTitle = "Plan winter beds";
  const afterResolution = "A new note after the conflict.\n";
  const afterStop = "Prune the apple tree this weekend.\n";
  const stoppedEdit = "A new note after the conflict. Check the frost cover.\n";
  const mixedNote = "beds.md";
  const firstMixedNote = "Prepare the beds on Tuesday.\n";
  const nextMixedNote = "Prepare the beds on Tuesday and Friday.\n";
  const firstMixedChat = "first-mixed-chat";
  const nextMixedChat = "next-mixed-chat";
  const restoredNotePath = "after-restore.md";
  const restoredNote = "Seeds.\n";
  const offlineNotePath = "before-closing.md";
  const offlineNote = "Check on the seedlings before the evening.\n";
  const waitClosePath = "water-before-closing.md";
  const waitCloseNote = "Water the seedlings tomorrow morning.\n";
  const laterNote =
    "The publisher added this while the other device was closed.\n";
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
          timeout:
            aging &&
            [
              "references",
              "signedOut",
              "ownerBase",
              "peerBase",
              "ownerWrote",
              "peerResumed",
              "ownerReceived",
            ].includes(field)
              ? 540000
              : timeout,
          interval: 200,
        }),
    };
  };
  const compact = (value) => value.replace(/[-\s]/gu, "");
  const displayed = (selector, root = document) => {
    const node = root.querySelector(selector);
    return node?.getClientRects().length && node.textContent.trim();
  };
  const aliases = (root) =>
    [...root.querySelectorAll(".sync-identity-name")].map((node) =>
      node.textContent.trim(),
    );
  const toHex = (bytes) =>
    Array.from(bytes, (byte) => byte.toString(16).padStart(2, "0")).join("");
  const compare = async (channel, request, root) => {
    const code = await wait(
      () => displayed(".pairing-code", root),
      "Verification code not visible",
    );
    require(!root.querySelector(".situate-loading"));
    await channel.publish("code", `${request}:${code}`);
    require(
      (await wait(
        () => channel.request("matched", request),
        "Other device did not display a verification code",
        { timeout: 60000, interval: 200 },
      )) === "yes",
    );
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
  const verifyDeviceActivation = async (scope, enabled) => {
    const { plugins } = await invoke("plugin_runtime", {
      scope,
      request: { operation: "list" },
    });
    const plugin = plugins.find(({ id }) => id === "garden-notes");
    require(plugin?.enabled === enabled && !plugin.error);
    require(enabled ? Boolean(plugin.revision) : plugin.revision === undefined);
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
      { timeout: aging ? 240000 : 60000, interval: 150 },
    );
  const mixedSettled = async (sync, previous) => {
    await sync("syncNow");
    return wait(
      async () => {
        const status = await sync();
        if (status.phase === "reconciliationRequired")
          throw new Error(
            "Independent file and conversation changes did not converge",
          );
        return (
          status.phase === "quiet" &&
          !status.knownPending &&
          status.lastIntegratedAt > previous.lastIntegratedAt &&
          status
        );
      },
      "Mixed changes did not synchronize",
      { timeout: 60000, interval: 150 },
    );
  };
  const verifyMixedChat = async (scope, conversation) => {
    const page = await invoke("ai_conversation_history", {
      scope,
      conversation,
      limit: 10,
    });
    require(
      page.metadata.selectedEntryId === "garden-finished" &&
        page.entries.length === 5,
    );
    const [user, call, result, assistant, run] = page.entries;
    require(call.data.message.content[0].name === "garden_inventory");
    require(result.data.message.content[0].text === "There are two seedlings.");
    require(run.type === "run" && run.data.state === "completed");
    require(
      user.id === "user-1" &&
        user.data.message.content[0].text === "Check the beds.",
    );
    require(
      assistant.id === "assistant-1" &&
        assistant.data.message.content[0].text === "Check the soil.",
    );
    const reference = user.data.message.content[1].data;
    require(reference.startsWith("attachment:"));
    const attachment = await invoke("ai_attachment_read", {
      scope,
      id: reference.slice(11),
    });
    require(attachment.reference.name === "beds.png");
    require(attachment.bytes.join(",") === "137,80,78,71,13,10,26,10,0,255");
  };
  const verifyGardenContinuation = async (
    scope,
    conversation = "garden-00",
  ) => {
    const page = await invoke("ai_conversation_history", {
      scope,
      conversation,
      limit: 15,
    });
    require(page.metadata.selectedEntryId === "water-run");
    const result = page.entries.find((entry) => entry.id === "tool-result");
    require(result.data.message.content[0].text === "There are two seedlings.");
    const answer = page.entries.find((entry) => entry.id === "water-answer");
    require(
      answer.data.message.content[0].text === "Water the seedlings on Friday.",
    );
    const question = page.entries.find((entry) => entry.id === "water-request");
    const reference = question.data.message.content[1].data;
    require(reference.startsWith("attachment:"));
    const attachment = await invoke("ai_attachment_read", {
      scope,
      id: reference.slice(11),
    });
    require(attachment.reference.name === "garden-plan.png");
    require(attachment.bytes.join(",") === "137,80,78,71,13,10,26,10,1");
  };
  const verifyMixedSidebar = async (conversation, title) => {
    const listed = () =>
      [
        ...document.querySelectorAll(
          `[data-conversation-id="${conversation}"] .conversation-title`,
        ),
      ].some((item) => visible(item) && item.textContent.trim() === title);
    if (!listed()) {
      const navigation = [
        ...document.querySelectorAll('button[aria-label="Open navigation"]'),
      ].find(visible);
      navigation?.click();
    }
    await wait(
      listed,
      "The received conversation did not appear in the sidebar",
    );
  };
  const file = (scope, operation, path, text) =>
    invoke("files_request", {
      request: { workspaceId: scope, operation, path, text },
    });
  const readText = async (scope, path) => {
    const reply = await file(scope, "read", path);
    require(reply.status === "ok");
    return reply.document.version.text;
  };
  const read = async (scope, path, expected) => {
    require((await readText(scope, path)) === expected);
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
  const diverge = async (scope, gateText, destination, title) => {
    await edit(scope, gate, gateText);
    const cleanAnchor = await capture(scope, gate);
    await read(scope, originalTask, taskText("Plan beds"));
    const renamed = await invoke("files_request", {
      request: {
        workspaceId: scope,
        operation: "rename",
        path: originalTask,
        destination,
      },
    });
    require(renamed.status === "ok");
    await edit(scope, destination, taskText(title));
    const renameAnchor = await capture(scope, destination);
    return `${cleanAnchor.anchorRevision}:${renameAnchor.anchorRevision}`;
  };
  const checkResolution = async (
    scope,
    channel,
    { notice, expectedId } = {},
  ) => {
    await read(scope, gate, mergedGate);
    const primary = taskText(receiverTitle);
    await read(scope, primaryTask, primary);
    const copy = await readText(scope, conflictCopy);
    const id = copy.match(
      /<!-- situate-task-id: ([0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[89ab][0-9a-f]{3}-[0-9a-f]{12}) -->/u,
    )?.[1];
    require(id && id !== originalId && (!expectedId || expectedId === id));
    require(copy === taskText(publisherTitle, id));
    if (notice) {
      const reply = await invoke("workspace_sync_runtime", {
        scope,
        request: { action: "status" },
      });
      require(reply.scope === scope && reply.preservedFiles?.length === 1);
      require(
        reply.preservedFiles[0].primary === primaryTask &&
          reply.preservedFiles[0].copy === conflictCopy,
      );
    }
    const reference = (path, anchorRevision) => ({
      kind: "live",
      workspaceId: scope,
      path,
      anchorRevision,
    });
    for (const [field, from, to, expected] of [
      ["receiverEdited", primaryTask, primaryTask, primary],
      ["publisherEdited", publisherTask, conflictCopy, copy],
    ]) {
      const [gateRevision, renameRevision] = (
        await channel.request(field)
      ).split(":");
      await resolve(scope, reference(gate, gateRevision), gate, mergedGate);
      await resolve(scope, reference(from, renameRevision), to, expected);
    }
    return id;
  };
  const publishFile = async (scope, path, contents, markBackground) => {
    const sync = runtime(scope);
    const before = await quiet(sync);
    await markBackground?.("save-file-for-background-sync");
    require((await file(scope, "create", path, contents)).status === "saved");
    if (!markBackground) await sync("syncNow");
    return quiet(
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
  const linkedLabel = "Synchronization is on";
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
    await mark("approver-names");
    await heading("Connect another device");
    const enrolled = await invoke("sync_pairing", {
      request: { action: "references", scope },
    });
    require(enrolled.kind === "references");
    const [copy, device] = [compact(enrolled.copy), compact(enrolled.device)];
    require(!document.querySelector(".pairing-names"));
    require(state.current.name === "Garden");
    const hostname = await fixture("hostname");
    await mark("approver-inbox-with-occupied-account");
    await wait(async () => (await fixture("holdPairingAccount")) === "held");
    try {
      await click("Review device requests");
      const dialog = await wait(() =>
        document.querySelector("dialog.error-dialog[open]"),
      );
      const message = displayed("[role=alert]", dialog);
      if (
        message ===
        "Couldn’t continue device approval. Try again or use the workspace recovery key."
      ) {
        await mark("approver-inbox-reported-generic-error");
      }
      require(
        message ===
          "Another sync action is in progress. Try again when it’s finished.",
      );
      await click("Dismiss", dialog);
    } finally {
      await fixture("releasePairingAccount");
    }
    await mark("approver-empty-inbox-with-saved-account");
    await click("Review device requests");
    await heading("Device requests");
    const inbox = await wait(() =>
      [...document.querySelectorAll("dialog[open]")].find((dialog) =>
        dialog.textContent.includes("No device requests."),
      ),
    );
    await click("Close", inbox);
    await mark("share-publisher-references");
    await channel.publish("references", `${copy}:${device}`);
    const waitingForPeer = `Waiting for confirmation on ${hostname}.`;
    const review = async (field, timeout) => {
      const [, request] = (await channel.take(field, timeout)).split(":");
      // Both device profiles run on the same VM.
      const requesterName = hostname;
      await mark(`approver-review-${field}`);
      await click("Review device requests");
      await heading("Device requests");
      const candidate = await wait(
        () =>
          [...document.querySelectorAll(".pairing-requests button")].find(
            (button) =>
              button.getAttribute("aria-label") ===
              `Review request from ${requesterName}`,
          ),
        "Matching device request not listed",
      );
      const probe = field === "deniedOffer";
      const send = window.fetch;
      const blocked = new Map([
        ["join", "accountBusy"],
        ["poll", "waitingForCode"],
        ["confirmMatch", "accountBusy"],
      ]);
      const observed = new Map();
      if (probe) {
        const endpoint = window.__TAURI_INTERNALS__.convertFileSrc(
          "sync_pairing",
          "ipc",
        );
        window.fetch = async (url, options) => {
          const action =
            url === endpoint && JSON.parse(options.body).request.action;
          if (!blocked.has(action) || observed.has(action))
            return send.call(window, url, options);
          observed.set(action, false);
          await wait(
            async () => (await fixture("holdPairingAccount")) === "held",
          );
          try {
            await mark(`approver-${action}-with-occupied-account`);
            const response = await send.call(window, url, options);
            observed.set(
              action,
              response.headers.get("Tauri-Response") === "ok" &&
                (await response.clone().json()).kind === blocked.get(action),
            );
            return response;
          } finally {
            await fixture("releasePairingAccount");
          }
        };
      }
      try {
        candidate.click();
        await heading("Approve device access");
        const dialog = document.querySelector("dialog[open]");
        require(aliases(dialog)[0] === requesterName);
        if (probe)
          require(
            displayed("[role=status]", dialog) === "Opening device request…",
          );
        await compare(channel, request, dialog);
        if (probe)
          require(
            observed.get("join") === true && observed.get("poll") === true,
          );
        await click("Approve: codes match", dialog);
        if (probe) {
          await wait(
            () =>
              displayed(".situate-loading[role=status]", dialog) ===
              waitingForPeer,
            "The comparison did not continue after local contention",
          );
          require(observed.get("confirmMatch") === true);
          require(!document.querySelector("dialog.error-dialog[open]"));
        }
        return { request, dialog };
      } finally {
        if (probe) window.fetch = send;
      }
    };
    const denied = await review("deniedOffer", hosted ? 260000 : 125000);
    await mark("approver-await-denial");
    const grantSent = "Approval sent. Finish connecting on the other device.";
    const status = (dialog) => displayed("[role=status]", dialog);
    await wait(
      () => status(denied.dialog) === waitingForPeer,
      "Approving device did not wait for the other comparison",
    );
    await channel.publish("awaitDenial", denied.request);
    await wait(() => {
      require(status(denied.dialog) !== grantSent);
      return (
        displayed("dialog.error-dialog[open] [role=alert]") ===
        "Couldn’t continue device approval. Try again or use the workspace recovery key."
      );
    }, "Approval did not stop after the other device rejected the comparison");
    await click("Dismiss", document.querySelector("dialog.error-dialog[open]"));
    await click("Close", denied.dialog);
    require((await channel.take("denied")) === denied.request);
    await channel.publish("denialSeen", denied.request);

    const syncRestored = runtime(scope);
    const beforeRestored = await quiet(syncRestored);
    const approved = await review("offer", 60000);
    await wait(
      () => status(approved.dialog) === grantSent,
      "Approval not sent",
    );
    await click("Close", approved.dialog);
    if (await channel.request("authorization")) {
      await authorization(
        { state, mark, heading, click, fixture, signIn },
        "publisher",
      );
      return;
    }

    await mark("await-new-file-from-restored-copy");
    const anchor = await channel.take(
      "restoredUpload",
      hosted ? 750000 : 90000,
    );
    await mark("integrate-new-file-from-restored-copy");
    let observedPhase;
    let lastFileCheck = beforeRestored.lastIntegratedAt;
    await wait(
      async () => {
        const { phase, knownPending, lastIntegratedAt } = await syncRestored();
        if (phase !== observedPhase) {
          observedPhase = phase;
          await mark(`receive-restored-file-${phase}`);
        }
        if (
          phase !== "quiet" ||
          knownPending ||
          lastIntegratedAt <= lastFileCheck
        )
          return false;
        lastFileCheck = lastIntegratedAt;
        const result = await invoke("files_request", {
          request: { workspaceId: scope, operation: "snapshot" },
        });
        return (
          result.status === "ok" &&
          result.snapshot.entries.some(({ path }) => path === restoredNotePath)
        );
      },
      "The publisher did not integrate the restored copy's new file",
      { timeout: 90000, interval: 250 },
    );
    await read(scope, restoredNotePath, restoredNote);
    require((await capture(scope, restoredNotePath)).anchorRevision === anchor);
    await verifyDeviceActivation(scope, true);
    await mark("verified-restored-file-on-publisher");
    await channel.publish("restoredReceived");

    if (hosted || (await channel.request("reconnectOnly"))) {
      if (!hosted) await channel.take("binding");
      await publishFile(scope, "continued.md", afterResolution, mark);
      await mark("file-published-by-background-sync");
      await channel.publish("continued");
      if (!hosted) await publisherReconnect(scope, channel, mark);
      return;
    }

    await mark("await-note-from-reopened-device");
    await channel.take("offlineSynced");
    await wait(
      async () => {
        const result = await invoke("files_request", {
          request: { workspaceId: scope, operation: "snapshot" },
        });
        return (
          result.status === "ok" &&
          result.snapshot.entries.some(({ path }) => path === offlineNotePath)
        );
      },
      "The reopened peer's note did not reach the publisher",
      { timeout: 60000, interval: 300 },
    );
    await read(scope, offlineNotePath, offlineNote);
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

    await mark("automatically-publish-existing-file-write");
    await channel.take("directoryApplied");
    const beforeWrite = await quiet(sync);
    await read(scope, gate, seed);
    await edit(scope, gate, oneSidedGate);
    const writePublished = await quiet(
      sync,
      (status) => status.lastIntegratedAt > beforeWrite.lastIntegratedAt,
    );
    await channel.publish("writePublished");

    await mark("record-offline-publisher-branch");
    await channel.take("receiverEdited");
    const anchors = await diverge(
      scope,
      publisherEdit,
      publisherTask,
      publisherTitle,
    );
    await mark("publish-publisher-branch");
    await channel.publish("publisherOnline");
    await sync("syncNow");
    const ownEdit = await quiet(
      sync,
      (status) => status.lastIntegratedAt > writePublished.lastIntegratedAt,
    );
    await channel.publish("publisherEdited", anchors);
    const expectedId = await channel.take("resolutionSent");
    await mark("adopt-merge-and-renamed-copy");
    await sync("syncNow");
    await quiet(
      sync,
      (status) => status.lastIntegratedAt > ownEdit.lastIntegratedAt,
    );
    await mark("verify-publisher-resolution");
    await checkResolution(scope, channel, { notice: true, expectedId });
    await publishFile(scope, "continued.md", afterResolution);
    await channel.publish("continued");

    const beforeMixed = await quiet(sync);
    await channel.take("firstMixOffline");
    await mark("record-note-before-chat-publication");
    require(
      (await file(scope, "create", mixedNote, firstMixedNote)).status ===
        "saved",
    );
    await channel.publish("firstMixNote");
    await channel.take("firstMixHead");
    await mark("merge-remote-chat-with-local-note");
    const firstMerged = await mixedSettled(sync, beforeMixed);
    await mark("read-first-received-chat");
    await read(scope, mixedNote, firstMixedNote);
    await verifyMixedChat(scope, firstMixedChat);
    await mark("show-first-received-chat-in-navigation");
    await verifyMixedSidebar(firstMixedChat, "First garden record");
    await channel.publish("firstMixMerged");

    await channel.take("nextMixOffline");
    await mark("record-next-note-on-merged-base");
    await edit(scope, mixedNote, nextMixedNote);
    await channel.publish("nextMixNote");
    await channel.take("nextMixChat");
    const noteSent = await mixedSettled(sync, firstMerged);
    await channel.publish("nextMixHead");
    await channel.take("nextMixMerged");
    await mark("receive-next-chat-on-merged-base");
    await mixedSettled(sync, noteSent);
    await mark("read-next-received-chat");
    await verifyMixedChat(scope, firstMixedChat);
    await verifyMixedChat(scope, nextMixedChat);
    await mark("show-next-received-chat-in-navigation");
    await verifyMixedSidebar(firstMixedChat, "First garden record");
    await verifyMixedSidebar(nextMixedChat, "Next garden record");

    await mark("publish-workspace-appearance");
    const beforeSettings = await quiet(sync);
    const appearance = await invoke("appearance_snapshot", { scope });
    await invoke("appearance_update", {
      scope,
      accent: "lemon",
      expectedRevision: appearance.revision,
    });
    await mixedSettled(sync, beforeSettings);
    const settingsSent = await quiet(sync);
    await mark("open-conversation-before-peer-continues-it");
    await verifyMixedSidebar("garden-00", "Earlier garden work");
    [
      ...document.querySelectorAll(
        '[data-conversation-id="garden-00"] .conversation-title',
      ),
    ]
      .find(visible)
      .click();
    const textVisible = (pane, role, text) =>
      [...pane.querySelectorAll(`.messages .message.${role}`)].some(
        (message) => visible(message) && message.textContent.includes(text),
      );
    const openChat = await wait(
      () =>
        [...document.querySelectorAll(".chat-pane")].find(
          (pane) =>
            visible(pane) && textVisible(pane, "user", "Count the seedlings."),
        ),
      "The receiving client did not show the original conversation",
    );
    require(
      !textVisible(openChat, "assistant", "Water the seedlings on Friday."),
    );
    await channel.publish("settingsHead");
    await channel.take("settingsApplied");

    await mark("receive-existing-conversation-continuation");
    await channel.take("continuedChat");
    await mixedSettled(sync, settingsSent);
    await verifyGardenContinuation(scope);
    await mark("show-received-continuation-in-the-open-conversation");
    await wait(
      () =>
        openChat.isConnected &&
        visible(openChat) &&
        textVisible(openChat, "user", "When should I water the seedlings?") &&
        textVisible(openChat, "assistant", "Water the seedlings on Friday."),
      "The synchronized turn did not appear in the conversation that was already open",
      { timeout: 8000, interval: 100 },
    );
    const beforePlugin = await quiet(sync);
    await channel.publish("chatApplied");

    await mark("publish-inactive-plugin-with-schedule");
    await fixture("saveGardenPlugin", scope);
    await mixedSettled(sync, beforePlugin);
    const pluginSent = await quiet(sync);
    await channel.publish("pluginHead");
    await channel.take("pluginApplied");

    await mark("publish-inactive-plugin-revision");
    await fixture("reviseGardenPlugin", scope);
    const revised = await mixedSettled(sync, pluginSent);
    await channel.publish("pluginRevision");
    await channel.take("revisionSeen");

    await mark("publish-existing-schedule-change");
    await invoke("plugin_schedules", {
      scope,
      request: {
        operation: "pause",
        plugin: "garden-review",
        schedule: "daily",
        paused: true,
      },
    });
    const scheduleSent = await mixedSettled(sync, revised);
    await channel.publish("scheduleHead");
    await channel.take("scheduleSeen");

    await channel.take("draftReady");
    await mark("publish-continuation-draft-and-settings");
    await fixture("continueAfterDraft", scope);
    const note = await file(scope, "read", gate);
    const prepared = await invoke("files_request", {
      request: {
        workspaceId: scope,
        operation: "stage",
        path: gate,
        base: note.document.version,
        text: "Draft: open the gate after lunch.\n",
      },
    });
    require(prepared.status === "ok");
    await mark("staged-editor-draft");
    const appearanceBeforeDraft = await invoke("appearance_snapshot", {
      scope,
    });
    await invoke("appearance_update", {
      scope,
      accent: "peach",
      expectedRevision: appearanceBeforeDraft.revision,
    });
    const { language, formats } = await invoke("localization_snapshot", {
      scope,
    });
    await invoke("localization_update", {
      scope,
      preferences: { language, formats: { ...formats, date: "dmy-slash" } },
      expected: { language, formats },
    });
    const shortcuts = await invoke("keyboard_shortcuts_snapshot", { scope });
    await invoke("keyboard_shortcuts_update", {
      scope,
      request: {
        action: "chat.new",
        expectedRevision: shortcuts.revision,
        change: { kind: "set", keys: "Control+Alt+F9" },
      },
    });
    await channel.publish("draftOnline");
    const draftSent = await mixedSettled(sync, scheduleSent);
    await channel.publish("draftHead");
    await channel.take("receiveCut");
    await mark("publish-after-receiver-interruption");
    await publishFile(scope, "after-interruption.md", laterNote);
    const laterSent = await mixedSettled(sync, draftSent);
    await channel.publish("receiveHead");
    await channel.take("draftStored", 125000);
    await mark("publish-updated-draft");
    const updated = await invoke("files_request", {
      request: {
        workspaceId: scope,
        operation: "stage",
        path: gate,
        base: note.document.version,
        text: "Draft: repair the latch tomorrow.\n",
      },
    });
    require(updated.status === "ok");
    await mixedSettled(sync, laterSent);
    await channel.publish("draftNewHead");
    await channel.take("draftUpdated");

    await mark("publish-after-peer-stops");
    await channel.take("stopped");
    await publishFile(scope, "pruning.md", afterStop);
    await channel.publish("last");
  }

  async function publisherReconnect(scope, channel, mark) {
    await channel.take("stopped");
    const sync = runtime(scope);
    const published = await publishFile(scope, "pruning.md", afterStop);
    await channel.publish("last");
    await channel.take("reconnectCancel");
    await mark("check-publisher-while-peer-stopped");
    const check = await sync("syncNow");
    require(Number.isSafeInteger(check.checkId));
    const isolated = await quiet(
      sync,
      (status) => status.checkId === check.checkId,
    );
    require(isolated.lastIntegratedAt === published.lastIntegratedAt);
    await read(scope, "continued.md", afterResolution);
    await channel.publish("reconnectReady");
    await mark("await-reconnected-peer-publication");
    const [, reconnected] = await Promise.all([
      channel.take("reconnected"),
      mixedSettled(sync, isolated),
    ]);
    await read(scope, "continued.md", stoppedEdit);
    await read(scope, "pruning.md", afterStop);
    await mark("verify-publication-before-waited-close");
    await channel.publish("readyToWait");
    await channel.take("waitCloseDone", 120000);
    await mixedSettled(sync, reconnected);
    await read(scope, waitClosePath, waitCloseNote);
    await channel.take("signOutDone", 90000);
    await mark("verify-other-device-still-signed-in");
    const checkAfterSignOut = await sync("syncNow");
    require(Number.isSafeInteger(checkAfterSignOut.checkId));
    await quiet(sync, (status) => status.checkId === checkAfterSignOut.checkId);
  }

  async function chooser({
    mark,
    heading,
    click,
    fixture,
    openCatalog,
    download,
    observeSyncIpc,
  }) {
    const channel = wire(fixture);
    await mark("await-publisher-references");
    const [copy, device] = (
      await channel.take("references", hosted ? 210000 : 75000)
    ).split(":");
    const workspaceName = "Garden";
    const deviceName = await fixture("hostname");
    if (hosted) {
      // The service shares a one-minute resend limit across both profiles.
      await mark("wait-for-sign-in-cooldown");
      await new Promise((resolve) => {
        setTimeout(resolve, 61000);
      });
    }
    await openCatalog();
    const catalogCopy = await wait(
      () =>
        [...document.querySelectorAll(".restore-catalog li")].find(
          (row) => aliases(row)[0] === workspaceName,
        ),
      "No workspace with the name shown on the other device",
    );
    const access = await observeSyncIpc("sync_restore", "access", () =>
      catalogCopy.querySelector("button").click(),
    );
    require(compact(access.request.selected.copy) === copy);
    await heading("Unlock this workspace");
    require(
      displayed(".restore-selection .sync-identity-name") === workspaceName,
    );
    await click("Choose a device");
    const approver = await wait(
      () =>
        [...document.querySelectorAll('dialog[open] [role="option"]')].find(
          (option) => option.textContent.trim() === deviceName,
        ),
      "No approving option matched the name shown on the other device",
    );
    approver.click();
    await mark("requester-start-with-occupied-account");
    await wait(async () => (await fixture("holdPairingAccount")) === "held");
    try {
      await click("Send device request");
      const dialog = await wait(() =>
        document.querySelector("dialog.error-dialog[open]"),
      );
      const message = displayed("[role=alert]", dialog);
      if (
        message ===
        "Couldn’t continue device approval. Try again or use the workspace recovery key."
      ) {
        await mark("requester-start-reported-generic-error");
      }
      require(
        message ===
          "Another sync action is in progress. Try again when it’s finished.",
      );
      require(!displayed(".pairing-code"));
      await click("Dismiss", dialog);
    } finally {
      await fixture("releasePairingAccount");
    }
    const requestAccess = async (field) => {
      const chooser = document.querySelector(".pairing-chooser");
      require(
        displayed(".pairing-device [role=combobox]", chooser) === deviceName,
      );
      await mark(`requester-${field}`);
      const started = await observeSyncIpc("sync_pairing", "start", () =>
        click("Send device request"),
      );
      require(
        started.reply.kind === "started" &&
          compact(started.request.approver) === device,
      );
      const requester = compact(started.request.selected.device);
      const request = toHex(started.reply.request);
      require(requester !== device);
      await wait(
        () =>
          displayed(".situate-loading[role=status]", chooser) ===
          "Waiting for approval.",
        "The requesting device did not show the pending approval",
      );
      await channel.publish(field, `${requester}:${request}`);
      await compare(channel, request, chooser);
      return request;
    };
    const denied = await requestAccess("deniedOffer");
    require((await channel.take("awaitDenial")) === denied);
    await mark("requester-reject-comparison");
    // Exercise a negative user comparison without altering either displayed code.
    await click("Codes don’t match");
    await wait(() => {
      require(!document.querySelector("dialog.error-dialog[open]"));
      return displayed(".pairing-device [role=combobox]");
    }, "The locked workspace did not offer a fresh request after rejection");
    await heading("Unlock this workspace");
    require(!displayed(".pairing-code"));
    const snapshot = await invoke("workspace_snapshot");
    require(
      snapshot.ready &&
        !snapshot.current &&
        !snapshot.known.length &&
        !snapshot.open.length &&
        !snapshot.failures.length,
    );
    await channel.publish("denied", denied);
    require((await channel.take("denialSeen")) === denied);

    await requestAccess("offer");
    await click("Codes match");
    const downloadStart = performance.now();
    await download("Paired garden");
    if (hosted) return;
    if (aging?.chats)
      await mark(
        `aging-download-chooser-ms-${Math.round(performance.now() - downloadStart)}`,
      );
    if (await channel.request("authorization")) {
      await channel.take("ownerBase");
      await channel.take("peerBase");
      await mark("sign-out-on-all-devices");
      require(await invoke("workspace_action", { action: "entry" }));
      await click("Application actions");
      await click("Situate account");
      await heading("Situate account");
      const email = await fixture("email");
      const actions = await wait(
        () =>
          document
            .querySelector(".sign-ins button")
            ?.getAttribute("aria-label") === `Account actions for ${email}` &&
          document.querySelector(".sign-ins button"),
        "Account was not listed",
      );
      actions.click();
      await click("Sign out on all devices");
      await heading("Sign out on all devices");
      const dialog = document.querySelector("dialog[open]");
      await click("Sign out on all devices", dialog);
      await wait(() => {
        require(!document.querySelector("dialog.error-dialog[open]"));
        return !dialog.isConnected || !dialog.open;
      }, "Sign-out was not confirmed");
      await channel.publish("signedOut");
      if (aging?.chats) await aging.reopen(channel, mark);
      return;
    }

    await reopenAfterClose(fixture, mark, "binding");
    if (!(await channel.request("reconnectOnly")))
      await reopenAfterClose(fixture, mark, "closeOffline");
    await reopenAfterClose(fixture, mark, "reopenPaused");
    if (await channel.request("reconnectOnly")) {
      await reopenAfterClose(fixture, mark, "waitCloseOnline");
      await reopenAfterClose(fixture, mark, "unreadableSync");
    }
  }

  async function authorization(
    { state, mark, settings, heading, click, fixture, signIn },
    role,
  ) {
    const owner = role === "publisher";
    const channel = wire(fixture);
    const { id: scope } = state.current;
    const sync = runtime(scope);
    if (!owner && aging?.chats) {
      const key = await channel.request("opening");
      if (key) {
        return aging.ready(channel, key, scope, readText, sync, quiet);
      }
    }
    const [copy, publisher] = (await channel.take("references")).split(":");
    const [peer] = (await channel.take("offer")).split(":");
    const device = owner ? publisher : peer;
    const hostname = await fixture("hostname");
    if (!owner) await settings();
    const checkIdentity = async () => {
      await heading("Connect another device");
      const identity = await invoke("sync_pairing", {
        request: { action: "references", scope },
      });
      require(
        identity.kind === "references" &&
          compact(identity.copy) === copy &&
          compact(identity.device) === device,
      );
      require(!document.querySelector(".pairing-names"));
      require((await invoke("workspace_snapshot")).current?.id === scope);
    };
    await mark("authorization-baseline");
    const baseline = await quiet(sync, (status) => status.lastIntegratedAt > 0);
    const sameCursor = (status) => {
      require(status.bindingId === baseline.bindingId);
      require(status.lastIntegratedAt === baseline.lastIntegratedAt);
    };
    await checkIdentity();
    await read(scope, gate, seed);
    if (aging && !owner) {
      await aging.verify(scope, readText);
      await mark("aging-restored-history");
    }
    await channel.publish(owner ? "ownerBase" : "peerBase", baseline.bindingId);
    await channel.take("signedOut");
    await mark("authorization-session-lost");
    const lost = async () => {
      const status = await sync();
      return status.phase === "signInRequired" && status;
    };
    sameCursor(
      await wait(lost, "The workspace still had a session", { timeout: 90000 }),
    );
    await heading("Sign in to continue syncing");
    await read(scope, gate, seed);
    await channel.publish(owner ? "ownerLost" : "peerLost");
    await channel.take(owner ? "peerLost" : "ownerRenewed", 155000);
    // Keep each paused state observable across two PostgreSQL polls before signing in again.
    const checkPaused = async () => {
      const until = performance.now() + 5000;
      await wait(
        async () => {
          const status = await sync();
          require(status.phase === "signInRequired");
          sameCursor(status);
          return performance.now() >= until;
        },
        "The signed-out workspace did not stay paused",
        { interval: 500 },
      );
    };
    await checkPaused();

    await mark("authorization-reauthenticate");
    await invoke("smoke_window_state", { focus: true });
    await click("Sign in to Situate");
    await signIn(false, { codeAction: "reauthCode" });
    sameCursor(await quiet(sync));
    await heading("Up to date");
    await checkIdentity();
    await read(scope, gate, seed);
    await channel.publish(owner ? "ownerRenewed" : "peerRenewed");

    const ownerNote = "opening-hours.md";
    const ownerEdit = "Open for visitors.\n";
    const peerEdit = "The garden gate needs a new latch.\n";
    if (owner) {
      await channel.take("peerRenewed", 155000);
      await mark("authorization-sign-out-peer");
      await click("Situate account");
      const email = await fixture("email");
      await wait(
        () =>
          document
            .querySelector(".sign-ins button")
            ?.getAttribute("aria-label") === `Account actions for ${email}`,
        "The selected account was not listed",
      );
      document.querySelector(".sign-ins button").click();
      await click("Signed-in devices");
      await heading("Signed-in devices");
      const dialog = document.querySelector("dialog[open]");
      const rows = await wait(() => {
        const entries = [...dialog.querySelectorAll("li")].filter(visible);
        return entries.length === 2 && entries;
      }, "Both sessions were not listed");
      const here = rows.find(
        (row) => displayed(".sync-identity-detail", row) === "This device",
      );
      require(here && !here.querySelector("button"));
      const other = rows.find((row) => row !== here);
      const target = aliases(other)[0];
      require(target.startsWith(hostname) && target !== aliases(here)[0]);
      await click("Sign out", other);
      await heading("Sign out on the selected device?");
      require(
        dialog.textContent.includes(email) && aliases(dialog)[0] === target,
      );
      await click("Sign out", dialog);
      await wait(
        () =>
          displayed('[role="status"]', dialog) ===
            "The selected sign-in has ended." &&
          dialog.querySelectorAll("li").length === 1 &&
          displayed(".sync-identity-detail", dialog) === "This device",
        "Remote sign-out did not leave just this session",
      );
      await click("Close", dialog);
      await channel.publish("remoteSignOut");
      await mark("authorization-await-paused-peer");
      await channel.take("peerTried", 90000);
      await mark("authorization-owner-publish");
      await read(scope, gate, seed);
      if (aging && !aging.chats && aging.name !== "chat")
        await aging.measure({ scope, click, sync, quiet, readText, mark });
      await publishFile(scope, ownerNote, ownerEdit);
      require((await sync()).bindingId === baseline.bindingId);
      await read(scope, ownerNote, ownerEdit);
      await channel.publish("ownerWrote");
      await channel.take("peerBlocked", 90000);
      const returnStart = aging && performance.now();
      await channel.take("peerResumed", 155000);
      await wait(
        async () => (await readText(scope, gate)) === peerEdit,
        "The original session did not receive the resumed peer's edit",
        { timeout: aging ? 240000 : 60000, interval: 250 },
      );
      await quiet(sync);
      if (aging)
        await mark(
          `aging-roundtrip-${Math.round(performance.now() - returnStart)}`,
        );
      await channel.publish("ownerReceived");
    } else {
      await channel.take("remoteSignOut");
      await mark("authorization-peer-paused");
      await heading("Sign in to continue syncing", 90000);
      sameCursor(await wait(lost, "The peer still had a session"));
      await edit(scope, gate, peerEdit);
      await read(scope, gate, peerEdit);
      await channel.publish("peerTried");
      await channel.take("ownerWrote", 90000);
      await checkPaused();
      await read(scope, gate, peerEdit);
      await channel.publish("peerBlocked");
      await mark("authorization-resume-after-remote-sign-out");
      await invoke("smoke_window_state", { focus: true });
      await click("Sign in to Situate");
      await signIn(false, { codeAction: "remoteSignInCode" });
      const resumed = aging && performance.now();
      await quiet(
        sync,
        (status) => status.lastIntegratedAt > baseline.lastIntegratedAt,
      );
      require((await sync()).bindingId === baseline.bindingId);
      await checkIdentity();
      await read(scope, gate, peerEdit);
      await read(scope, ownerNote, ownerEdit);
      if (aging && !aging.chats && aging.name !== "chat") {
        await read(scope, "Daily.md", aging.expected);
        await mark(`aging-catchup-${Math.round(performance.now() - resumed)}`);
      }
      await channel.publish("peerResumed");
      await channel.take("ownerReceived", 90000);
    }
    if (aging?.chats) {
      await aging.measureScale({
        owner,
        scope,
        click,
        sync,
        quiet,
        readText,
        channel,
        fixture,
        mark,
      });
      return owner;
    }
    if (aging?.name === "chat")
      await aging.measureChat({
        owner,
        scope,
        sync,
        quiet,
        channel,
        fixture,
        mark,
        verifyChat: () => verifyMixedChat(scope, firstMixedChat),
        verifyTurn: () => verifyGardenContinuation(scope, firstMixedChat),
      });
  }

  async function reopenAfterClose(fixture, mark, stage) {
    const channel = wire(fixture);
    if (stage === "binding") {
      await mark("await-restored-copy-publication-before-close");
      await channel.take("restoredUpload", 90000);
      await mark("await-original-copy-integration-before-close");
      await channel.take("restoredReceived", 90000);
    }
    await mark(
      stage === "binding"
        ? "reopen-linked"
        : stage === "closeOffline"
          ? "reopen-after-offline-close"
          : stage === "waitCloseOnline"
            ? "reopen-after-waited-close"
            : stage === "unreadableSync"
              ? "reopen-after-unavailable-close-check"
              : "reopen-stopped",
    );
    const waiting = stage === "waitCloseOnline" || stage === "unreadableSync";
    await channel.take(
      stage,
      stage === "reopenPaused" || waiting ? 210000 : 30000,
    );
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
      { timeout: waiting ? 60000 : 30000, interval: 100 },
    );
    require(location.name === "Paired garden");
    if (stage === "closeOffline") await channel.publish("offlineClosed");
    if (stage === "waitCloseOnline") await channel.publish("waitCloseDone");
    if (stage === "unreadableSync") await channel.publish("unreadableClosed");
    require(
      await invoke("workspace_action", { action: "open", id: location.id }),
    );
  }

  async function openPendingClose(
    heading,
    click,
    title = "Some changes haven’t synced yet",
  ) {
    const navigation = document.querySelector(
      'button[aria-label="Open navigation"]',
    );
    if (navigation?.getBoundingClientRect().width) navigation.click();
    await click("Workspace menu");
    await click("Close workspace");
    await heading(title);
    return document.querySelector("dialog[open]");
  }

  async function closeWithPendingNote(heading, click, scope) {
    const dialog = await openPendingClose(heading, click);
    await click("Keep open", dialog);
    await wait(
      () => !dialog.open,
      "Keeping the workspace open did not dismiss the close dialog",
    );
    await read(scope, offlineNotePath, offlineNote);
    await click("Close now", await openPendingClose(heading, click));
  }

  async function waitForSyncBeforeClose(
    scope,
    sync,
    channel,
    mark,
    heading,
    click,
  ) {
    await channel.take("readyToWait");
    const current = await quiet(sync);
    require(Number.isSafeInteger(current.lastIntegratedAt));
    await channel.publish("waitCloseOffline", String(current.lastIntegratedAt));
    require(
      (await file(scope, "create", waitClosePath, waitCloseNote)).status ===
        "saved",
    );
    await mark("keep-waiting-while-offline");
    await click("Keep waiting", await openPendingClose(heading, click));
    await heading("Closing when synchronization finishes");
    require((await sync()).lastIntegratedAt === current.lastIntegratedAt);
    await read(scope, waitClosePath, waitCloseNote);
    await channel.publish("waitCloseOnline");
  }

  async function reconnectStoppedCopy({
    state,
    mark,
    heading,
    click,
    channel,
    sync,
    binding,
  }) {
    const { id: scope, display } = state.current;
    const review = async () => {
      await click("Reconnect this copy");
      const dialog = await wait(() => {
        if (document.querySelector("dialog.error-dialog[open]"))
          throw new Error(
            "Could not prepare reconnection of the registered folder",
          );
        return document.querySelector("dialog[open]:has(.reconnect-folder)");
      }, "Reconnect review did not open with the saved account");
      await heading("Reconnect this copy");
      require(displayed(".reconnect-folder dd", dialog) === display);
      return dialog;
    };
    const assertPaused = async () => {
      const status = await sync();
      require(
        status.bindingId === binding &&
          status.phase === "paused" &&
          status.checkId === null,
      );
      await read(scope, "continued.md", stoppedEdit);
    };

    await mark("cancel-reconnect-review");
    const dialog = await review();
    await assertPaused();
    await click("Cancel", dialog);
    await wait(() => !dialog.open, "Reconnect review did not close on cancel");
    await heading(pausedLabel);
    await assertPaused();
    await channel.publish("reconnectCancel");
    await channel.take("reconnectReady");

    await mark("confirm-reconnect-review");
    const confirmed = await review();
    await assertPaused();
    await click("Resume synchronization", confirmed);
    await heading("Up to date", 60000);
    await quiet(
      sync,
      (status) => status.bindingId === binding && status.lastIntegratedAt > 0,
    );
    await read(scope, "continued.md", stoppedEdit);
    await read(scope, "pruning.md", afterStop);
    await channel.publish("reconnected");
  }

  async function receiver({
    state,
    mark,
    settings,
    heading,
    click,
    fixture,
    resumed,
  }) {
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
    await mark("verify-paired-setup-status");
    await wait(async () => {
      const link = await invoke("workspace_sync_setup", {
        scope,
        request: { action: "status" },
      });
      require(link.kind === "status" && link.status !== "local");
      return link.status === "linked";
    }, "The opened workspace did not report its verified link");
    const binding = await channel.request("binding");
    if (!binding) {
      const installed = await quiet(sync);
      await read(scope, "gate.md", seed);
      await channel.publish("restoredOffline");
      await mark("create-and-edit-file-in-restored-workspace");
      require(
        (await file(scope, "create", restoredNotePath, "")).status === "saved",
      );
      await edit(scope, restoredNotePath, "Seed");
      await edit(scope, restoredNotePath, restoredNote);
      if (hosted) {
        await read(scope, restoredNotePath, restoredNote);
        await mark("await-backend-upgrade");
        require((await fixture("upgrade")) === "ready");
      }
      require((await fixture("capturePolls", "arm")) === "armed");
      await channel.publish("restoredOnline");
      await mark("poll-open-workspace-during-capture");
      await wait(
        async () => (await fixture("capturePolls", "status")) === "paused",
        "No open-workspace capture paused for the inventory reads",
        { timeout: 45000, interval: 250 },
      );
      for (let poll = 0; poll < 3; poll += 1) {
        const [shortcuts, inventory] = await Promise.all([
          invoke("keyboard_shortcuts_snapshot", { scope }),
          invoke("plugin_runtime", { scope, request: { operation: "list" } }),
        ]);
        require(shortcuts.bindings && Array.isArray(inventory.plugins));
        // Span multiple normal inventory polling intervals while the same capture is open.
        await new Promise((resolve) => {
          setTimeout(resolve, 2100);
        });
      }
      require((await fixture("capturePolls", "release")) === "released");
      await wait(
        async () => (await fixture("capturePolls", "status")) === "captured",
        "Polling invalidated the capture that was open during the reads",
      );
      await mark("publish-file-from-restored-workspace");
      let observedPhase;
      await wait(
        async () => {
          const status = await sync();
          if (status.phase !== observedPhase) {
            observedPhase = status.phase;
            await mark(`publish-restored-file-${observedPhase}`);
          }
          return (
            status.phase === "quiet" &&
            !status.knownPending &&
            status.lastIntegratedAt > installed.lastIntegratedAt
          );
        },
        "The restored device did not publish its edits",
        { timeout: 60000, interval: 250 },
      );
      await channel.publish(
        "restoredUpload",
        (await capture(scope, restoredNotePath)).anchorRevision,
      );
      await mark("await-original-client-file-integration");
      await channel.take("restoredReceived", 95000);
      if (hosted) {
        await mark("await-publisher-reply");
        await channel.take("continued", 95000);
        await wait(
          async () => {
            const result = await file(scope, "read", "continued.md");
            return (
              result.status === "ok" &&
              result.document.version.text === afterResolution
            );
          },
          "The publisher's reply did not reach the restored workspace",
          { timeout: 90000, interval: 300 },
        );
        await quiet(sync);
        await invoke("finish_smoke_test", { error: null });
        return;
      }
      await verifyDeviceActivation(scope, false);
      await channel.publish("binding", installed.bindingId);
      close();
      return;
    }
    await mark("verify-reopened-runtime-binding");
    const reopened = await wait(async () => {
      const reply = await invoke("workspace_sync_runtime", {
        scope,
        request: { action: "status" },
      });
      require(reply.scope === scope);
      if (reply.status) require(reply.status.bindingId === binding);
      return reply.status;
    }, "The reopened workspace did not report its synchronization binding");
    if (await channel.request("reconnectOnly")) {
      if (await channel.request("waitCloseDone")) {
        await mark("verify-waited-close-on-reopen");
        require(reopened.bindingId === binding);
        await read(scope, waitClosePath, waitCloseNote);
        if (await channel.request("unreadableClosed")) {
          await quiet(sync);
          await click("Situate account");
          const email = await fixture("email");
          const actions = await wait(
            () => document.querySelector(".sign-ins button"),
            "Missing saved account",
          );
          require(
            actions.getAttribute("aria-label") ===
              `Account actions for ${email}`,
          );
          await channel.publish("signOutOffline");
          await mark("sign-out-on-this-device-offline");
          actions.click();
          await click("Sign out on this device");
          await wait(() => {
            require(!document.querySelector("dialog[open]"));
            return displayed(".sync-account-view button") === "Sign in";
          }, "The signed-out account was still listed");
          const session = await invoke("sync_account", {
            request: { action: "session", email },
          });
          require(session.kind === "session" && !session.hasSavedSession);
          await mark("verify-local-session-retired");
          const blocked = await wait(
            async () => {
              const status = await sync();
              return status.phase === "signInRequired" && status;
            },
            "The local workspace did not pause after sign-out",
            { timeout: 60000 },
          );
          require(
            blocked.bindingId === binding &&
              blocked.lastIntegratedAt === reopened.lastIntegratedAt,
          );
          await read(scope, waitClosePath, waitCloseNote);
          await channel.publish("signOutOnline");
          await mark("await-device-session-revocation");
          await channel.take("signOutCleared");
          await channel.publish("signOutDone");
          await invoke("finish_smoke_test", { error: null });
          return;
        }
        await channel.publish("unreadableSync");
        await mark("close-with-unreadable-sync-state");
        const dialog = await openPendingClose(
          heading,
          click,
          "Couldn’t check synchronization",
        );
        await click("Keep open", dialog);
        await wait(
          () => !dialog.open,
          "The unavailable check dialog did not dismiss",
        );
        await read(scope, waitClosePath, waitCloseNote);
        await click(
          "Close now",
          await openPendingClose(
            heading,
            click,
            "Couldn’t check synchronization",
          ),
        );
        return;
      }
      if (await channel.request("reopenPaused")) {
        await reconnectStoppedCopy({
          state,
          mark,
          heading,
          click,
          channel,
          sync,
          binding,
        });
        await waitForSyncBeforeClose(
          scope,
          sync,
          channel,
          mark,
          heading,
          click,
        );
        return;
      }
      await mark("await-reconnect-baseline-note");
      await channel.take("continued");
      await wait(
        async () => {
          const result = await invoke("files_request", {
            request: { workspaceId: scope, operation: "snapshot" },
          });
          return (
            result.status === "ok" &&
            result.snapshot.entries.some(({ path }) => path === "continued.md")
          );
        },
        "The peer's baseline note was not available",
        { timeout: 60000, interval: 300 },
      );
      await quiet(sync);
      await read(scope, "continued.md", afterResolution);
      await mark("stop-before-editing-the-registered-copy");
      await click("Stop syncing on this device");
      await heading("Stop syncing on this device?");
      await click("Stop syncing", document.querySelector("dialog[open]"));
      await heading("Sync stopped on this device");
      require((await sync()).phase === "paused");
      await channel.publish("stopped");
      await edit(scope, "continued.md", stoppedEdit);
      await read(scope, "continued.md", stoppedEdit);
      await channel.take("last");
      await channel.publish("reopenPaused");
      close();
      return;
    }
    if (resumed && !(await channel.request("reopenPaused"))) {
      await mark("resume-receive-after-process-exit");
      require(reopened.bindingId === binding);
      await fixture("assertSignInCount");
      const baseline = Number(await channel.request("draftReady"));
      require(Number.isSafeInteger(baseline) && baseline > 0);
      await finishDraftReceive(
        scope,
        sync,
        channel,
        baseline,
        mark,
        heading,
        click,
        close,
      );
      return;
    }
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
      await mark("verify-reopened-resolution");
      await checkResolution(scope, channel, {
        expectedId: await channel.request("resolutionSent"),
      });
      await read(scope, "continued.md", afterResolution);
      await read(scope, mixedNote, nextMixedNote);
      await verifyMixedChat(scope, firstMixedChat);
      await verifyMixedChat(scope, nextMixedChat);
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
    const pendingClose = await channel.request("closeOffline");
    if (!pendingClose) {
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
      require(Number.isSafeInteger(baseline.lastIntegratedAt));
      await channel.publish("closeOffline", String(baseline.lastIntegratedAt));
      require(
        (await file(scope, "create", offlineNotePath, offlineNote)).status ===
          "saved",
      );
      await mark("close-with-offline-changes");
      await closeWithPendingNote(heading, click, scope);
      return;
    }
    await mark("verify-local-note-after-offline-close");
    await read(scope, offlineNotePath, offlineNote);
    const previous = Number(pendingClose);
    await wait(async () => {
      const status = await sync();
      require(
        status.lastIntegratedAt === null || status.lastIntegratedAt <= previous,
      );
      return status.lastIntegratedAt === previous;
    }, "Offline closure advanced the last synchronized time");
    await channel.publish("offlineReopen");
    await mark("resume-offline-note-automatically");
    const baseline = await quiet(
      sync,
      (status) => status.lastIntegratedAt > previous,
    );
    await wait(
      () => time() === expectedTime(baseline.lastIntegratedAt),
      "The resumed sync time was not shown",
    );
    await channel.publish("offlineSynced");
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
    await mark("automatically-recover-interrupted-receive");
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
    const gateBeforeWrite = await capture(scope, gate);
    await channel.publish("directoryApplied");

    await mark("automatically-integrate-existing-file-write");
    await channel.take("writePublished");
    const writeInstalled = await quiet(
      sync,
      (status) =>
        status.bindingId === binding &&
        status.lastIntegratedAt > directoryInstalled.lastIntegratedAt,
    );
    await resolve(scope, gateBeforeWrite, gate, oneSidedGate);

    await mark("record-offline-receiver-branch");
    await channel.publish("conflictOffline");
    const anchors = await diverge(
      scope,
      receiverEdit,
      primaryTask,
      receiverTitle,
    );
    await channel.publish("receiverEdited", anchors);
    await channel.take("publisherEdited");
    await channel.publish("conflictOnline");
    await mark("publish-merge-and-renamed-copy");
    await sync("syncNow");
    const resolved = await quiet(
      sync,
      (status) => status.lastIntegratedAt > writeInstalled.lastIntegratedAt,
    );
    await mark("verify-receiver-resolution");
    const id = await checkResolution(scope, channel, { notice: true });
    await click("Dismiss conflict copy notice");
    await wait(
      () =>
        !document.querySelector(
          '.sync-status-card [aria-label="Dismiss conflict copy notice"]',
        ),
      "Conflict copy notice remained visible",
    );
    await channel.publish("resolutionSent", id);
    await channel.take("continued");
    await mark("receive-after-conflict");
    await sync("syncNow");
    const beforeMixed = await quiet(
      sync,
      (status) => status.lastIntegratedAt > resolved.lastIntegratedAt,
    );
    await read(scope, "continued.md", afterResolution);
    require(!beforeMixed.conflictNoticeId);
    await read(scope, primaryTask, taskText(receiverTitle));
    await read(scope, conflictCopy, taskText(publisherTitle, id));

    await channel.publish("firstMixOffline");
    await channel.take("firstMixNote");
    await mark("save-and-publish-offline-chat");
    await fixture("saveFirstMixedChat", scope);
    await channel.publish("firstMixChat");
    const chatSent = await mixedSettled(sync, beforeMixed);
    await channel.publish("firstMixHead");
    await channel.take("firstMixMerged");
    const firstMerged = await mixedSettled(sync, chatSent);
    await read(scope, mixedNote, firstMixedNote);
    await verifyMixedChat(scope, firstMixedChat);

    await channel.publish("nextMixOffline");
    await channel.take("nextMixNote");
    await mark("record-next-chat-on-merged-base");
    await fixture("saveNextMixedChat", scope);
    await channel.publish("nextMixChat");
    await channel.take("nextMixHead");
    await mark("merge-remote-note-with-local-chat");
    await mixedSettled(sync, firstMerged);
    await read(scope, mixedNote, nextMixedNote);
    await verifyMixedChat(scope, firstMixedChat);
    await verifyMixedChat(scope, nextMixedChat);
    const beforeSettings = await quiet(sync);
    await channel.publish("nextMixMerged");

    await mark("receive-workspace-appearance");
    await channel.take("settingsHead");
    await mixedSettled(sync, beforeSettings);
    const appearance = await invoke("appearance_snapshot", { scope });
    require(appearance.accent === "lemon");
    const settingsReceived = await quiet(sync);
    await channel.publish("settingsApplied");

    await mark("publish-existing-conversation-continuation");
    await fixture("continueGardenConversation", scope);
    await mark("publish-saved-conversation-continuation");
    const continuationSent = await mixedSettled(sync, settingsReceived);
    await channel.publish("continuedChat");
    await channel.take("chatApplied");
    await verifyGardenContinuation(scope);

    await mark("receive-inactive-plugin-with-schedule");
    await channel.take("pluginHead");
    await mark("check-received-plugin-revision");
    const pluginReceived = await mixedSettled(sync, continuationSent);
    await mark("verify-received-plugin-is-inactive");
    const listing = await invoke("plugin_runtime", {
      scope,
      request: { operation: "list" },
    });
    const plugin = listing.plugins.find((item) => item.id === "garden-review");
    require(plugin?.enabled === false);
    await channel.publish("pluginApplied");

    await mark("receive-inactive-plugin-revision");
    await channel.take("pluginRevision");
    const revisionReceived = await mixedSettled(sync, pluginReceived);
    const revised = await invoke("plugins_source", {
      scope,
      request: {
        operation: "read",
        pluginId: "garden-review",
        path: "SKILL.md",
      },
    });
    require(revised.text === "Review the revised garden notes.\n");
    await channel.publish("revisionSeen");

    await mark("receive-existing-schedule-change");
    await channel.take("scheduleHead");
    const scheduleReceived = await mixedSettled(sync, revisionReceived);
    const schedules = await invoke("plugin_schedules", {
      scope,
      request: { operation: "list" },
    });
    const schedule = schedules.schedules.find(
      (entry) => entry.plugin === "garden-review" && entry.id === "daily",
    );
    require(
      schedule?.paused === true &&
        schedule?.unavailable === true &&
        schedule?.runningHere === false,
    );
    await channel.publish("scheduleSeen");

    await mark("receive-detached-editor-draft");
    require(Number.isSafeInteger(scheduleReceived.lastIntegratedAt));
    await channel.publish(
      "draftReady",
      String(scheduleReceived.lastIntegratedAt),
    );
    await channel.take("draftHead");
    // The test runner must kill this process after the first owner install.
    await sync("syncNow");
    await wait(() => false, "The receiver was not interrupted", {
      timeout: 60000,
    });
  }

  async function finishDraftReceive(
    scope,
    sync,
    channel,
    baseline,
    mark,
    heading,
    click,
    close,
  ) {
    await channel.take("draftHead");
    await mark("adopt-published-editor-draft");
    let lastDraftPhase;
    await wait(
      async () => {
        const status = await sync();
        const phase = phaseOf(status);
        if (phase !== lastDraftPhase) await mark(`detached-draft-${phase}`);
        lastDraftPhase = phase;
        if (phase === "reconciliationRequired")
          throw new Error("An independent draft could not be retained");
        return (
          phase === "quiet" &&
          !status.knownPending &&
          status.lastIntegratedAt > baseline
        );
      },
      "The received draft did not settle",
      { timeout: 120000, interval: 150 },
    );
    await read(scope, "after-interruption.md", laterNote);
    const continuation = await invoke("ai_conversation_history", {
      scope,
      conversation: "garden-00",
      limit: 15,
    });
    require(continuation.metadata.selectedEntryId === "latch-run");
    const latchReplies = continuation.entries.filter(
      (entry) => entry.id === "latch-answer",
    );
    require(
      latchReplies.length === 1 &&
        latchReplies[0].data.message.content[0].text ===
          "Repair the latch tomorrow.",
    );
    await mark("verify-draft-is-detached");
    const files = await invoke("files_request", {
      request: { workspaceId: scope, operation: "snapshot" },
    });
    require(files.status === "ok" && files.snapshot.drafts.length === 0);
    await mark("verify-draft-did-not-edit-file");
    await read(scope, gate, mergedGate);
    require(
      (await invoke("appearance_snapshot", { scope })).accent === "peach",
    );
    require(
      (await invoke("localization_snapshot", { scope })).formats.date ===
        "dmy-slash",
    );
    require(
      (await invoke("keyboard_shortcuts_snapshot", { scope })).bindings.macos[
        "chat.new"
      ] === "Control+Alt+F9",
    );
    const firstDraft = await quiet(sync);
    await channel.publish("draftStored");

    await mark("receive-updated-draft");
    await channel.take("draftNewHead");
    await mixedSettled(sync, firstDraft);
    await read(scope, gate, mergedGate);
    await channel.publish("draftUpdated");

    await mark("stop-on-receiver");
    await click("Stop syncing on this device");
    await heading("Stop syncing on this device?");
    await click("Stop syncing", document.querySelector("dialog[open]"));
    await heading("Sync stopped on this device");
    require((await sync()).phase === "paused");
    await channel.publish("stopped");

    await mark("save-received-draft-as-new-file");
    await invoke("smoke_window_state", { focus: true });
    const navigation = document.querySelector(
      'button[aria-label="Open navigation"]',
    );
    if (navigation?.getBoundingClientRect().width) navigation.click();
    await click("Files");
    const text = "Draft: repair the latch tomorrow.\n";
    await mark("read-received-draft-record");
    const recovery = await invoke("files_request", {
      request: { workspaceId: scope, operation: "receivedDrafts" },
    });
    require(
      recovery.receivedDrafts.some(
        (entry) => entry.path === gate && entry.text === text,
      ),
    );
    await click("Received drafts");
    await mark("open-received-draft-dialog");
    const dialog = await wait(
      () =>
        document.querySelector('dialog[open][aria-label="Received drafts"]'),
      "Received drafts dialog did not open",
    );
    await mark("received-draft-dialog-open");
    const row = await wait(() => {
      const button = [...dialog.querySelectorAll("button")].find(
        (button) => button.textContent.trim() === gate && !button.disabled,
      );
      if (document.querySelector("dialog[open].error-dialog"))
        throw new Error("Could not load received drafts in Files");
      return button;
    }, "Received draft was not listed in Files");
    row.click();
    await mark("selected-received-draft");
    const input = await wait(
      () => dialog.querySelector("input"),
      "Recovery file name is unavailable",
    );
    require(dialog.querySelector("textarea").value === text);
    input.value = "Gate recovery";
    input.dispatchEvent(new Event("input", { bubbles: true }));
    await mark("save-received-draft-copy");
    await click("Save a copy", dialog);
    await wait(() => !dialog.open, "The received draft copy was not saved");
    await mark("verify-received-draft-copy");
    await read(scope, gate, mergedGate);
    await read(scope, "Gate recovery.md", text);
    await channel.take("last");
    require((await sync()).phase === "paused");
    await channel.publish("reopenPaused");
    close();
  }
  return {
    publisher,
    authorization,
    chooser,
    reopenAfterClose,
    receiver,
    reopenBaseline,
    checkStoppedReopen,
    checkResolution,
  };
})();
