(async () => {
  const invoke = window.__TAURI_INTERNALS__.invoke;
  const wait = (check, message, timeout = 30000) =>
    window.nativeSmokeWait.wait(check, message, { timeout });
  // The controller bounds the deliberate interruption separately from the app assertions.
  const resumed = async (transition) => {
    try {
      return await wait(
        () => invoke("mobile_smoke_resumed", { transition }),
        `${transition}-foreground`,
        60000,
      );
    } catch (error) {
      if (error?.name === "NativeSmokeTimeout")
        stage = `${transition}-background-timeout`;
      throw error;
    }
  };
  let stage = "bootstrap";
  try {
    const info = await invoke("mobile_smoke_info");
    if (info.phase === "cleanup") {
      await invoke("mobile_smoke_finish", { scope: null, failure: null });
      return;
    }
    const checkpoints = [];
    const progress = async (value) => {
      stage = value;
      checkpoints.push([stage, Date.now()]);
      await invoke("mobile_smoke_progress", { checkpoints });
    };
    const assert = (condition, message) => {
      if (!condition) throw new Error(message);
    };
    const sameIdentity = (actual, expected) =>
      actual &&
      Object.keys(actual).length === Object.keys(expected).length &&
      Object.keys(expected).every((key) => actual[key] === expected[key]);
    if (["onboarding", "resume", "guided"].includes(info.phase)) {
      const scope = await window.mobileOnboardingSmoke.exercise(info, progress);
      await progress("verify");
      await invoke("mobile_smoke_finish", { scope, failure: null });
      return;
    }
    if (info.phase === "exercise") {
      await progress("onboarding-reopen");
      await window.mobileOnboardingSmoke.unfinished(info.guidedWorkspace);
      stage = "workspace-parent";
      const parent = await invoke("smoke_parent");
      stage = "workspace-create";
      await invoke("smoke_create_fixture", {
        parent: parent.id,
        name: info.workspaceName,
      });
    }
    const opened = () =>
      wait(async () => {
        const snapshot = await invoke("workspace_snapshot");
        return (
          snapshot.ready &&
          snapshot.current?.name === info.workspaceName &&
          snapshot.current
        );
      }, "workspace-open");
    stage = "workspace-open";
    const workspace = await opened();
    const scope = workspace.id;
    if (info.phase === "reopen") {
      const dialog = await wait(
        () => document.querySelector("dialog.workspace-open-error[open]"),
        "restore-error",
      );
      assert(
        dialog.textContent.includes("Unavailable test folder"),
        "restore-location",
      );
      dialog.querySelector("button[autofocus]").click();
      await wait(() => !dialog.open, "dismiss-restore-error");
      assert((await opened()).id === scope, "restored-workspace");
    }
    await progress("workspace-prepare");
    try {
      await invoke("mobile_smoke_prepare", { scope });
    } catch (error) {
      if (typeof error === "string" && error.startsWith("sync-")) stage = error;
      throw error;
    }
    stage = "migration";
    const retained = await invoke("ai_conversation_snapshot", {
      scope,
      conversation: "compatibility",
    });
    assert(
      !retained.taskActive &&
        retained.record.draft === "written by A" &&
        !retained.record.runtime.runs.length,
      "migration-inactive-draft",
    );
    assert(
      retained.record.messages[0].content === "Retained synthetic message" &&
        retained.record.runtime.pending.length === 1 &&
        retained.record.runtime.pending[0].text === "Retained queued input" &&
        retained.record.runtime.pending[0].state === "pending",
      "migration-originals",
    );
    stage = "presentation";
    await wait(() => {
      document.querySelector(".unfolding-place button.skip")?.click();
      return document.querySelector(".topic-window");
    }, "application-shell");
    async function closeInactiveWorkspace() {
      await progress("workspace-close-inactive");
      const snapshot = () => invoke("workspace_snapshot");
      const other = (await snapshot()).open.find(
        (entry) => entry.name === info.guidedWorkspace,
      );
      assert(other && other.id !== scope, "inactive-workspace");
      const target = { scope: other.id };
      const [prepared, activity] = await Promise.all([
        invoke("ai_prepare_close", target),
        invoke("plugin_executor", {
          ...target,
          request: { operation: "activity" },
        }),
      ]);
      assert(
        !prepared.processes && !activity.runningActions,
        "inactive-workspace-idle",
      );
      await invoke("ai_cancel_close", target);
      assert(
        (await snapshot()).open.some(({ id }) => id === other.id),
        "inactive-workspace-retained",
      );
      await invoke("ai_prepare_close", target);
      await invoke("plugin_process_abort", target);
      await invoke("files_request", {
        request: { workspaceId: other.id, operation: "detach" },
      });
      assert(
        await invoke("workspace_action", { action: "close", id: other.id }),
        "inactive-workspace-close",
      );
      const remaining = await snapshot();
      assert(
        remaining.current?.id === scope &&
          !remaining.open.some(({ id }) => id === other.id),
        "inactive-workspace-closed",
      );
    }
    const conversation = info.conversation;
    const args = { scope, conversation };
    const file = (operation, extra = {}) =>
      invoke("files_request", {
        request: { workspaceId: scope, operation, ...extra },
      });
    async function verifySchedules() {
      const listSchedules = (request = { operation: "list" }) =>
        invoke("plugin_schedules", { scope, request });
      const plugin = "native-ios-worker";
      const schedule = "record-run";
      const rowById = (snapshot, id = schedule) =>
        snapshot.schedules.find(
          (row) => row.plugin === plugin && row.id === id,
        );
      const completed = (row, manual) =>
        row?.runs.some(
          (run) => Boolean(run.manual) === manual && run.status === "completed",
        );
      if (info.phase === "exercise") {
        await progress("schedule-discovery");
        await wait(async () => {
          stage = "schedule-discovery";
          const snapshot = await listSchedules();
          const recurring = rowById(snapshot);
          const weekly = rowById(snapshot, "weekly");
          if (!recurring?.runVersion) stage = "schedule-interval-version";
          else if (!recurring.devices.includes(snapshot.currentDevice))
            stage = "schedule-device";
          else if (!weekly?.runVersion) stage = "schedule-weekly-version";
          else if (!weekly.rule.timeZone) stage = "schedule-weekly-zone";
          else if (weekly.next > Date.now()) return true;
          else stage = "schedule-weekly-next";
          return false;
        }, "activities-discovered");
        await progress("schedule-automatic");
        await wait(
          async () => completed(rowById(await listSchedules()), false),
          "scheduled-export-completed",
        );
        const effect = await file("read", { path: "ios-scheduled-run.txt" });
        assert(
          effect.status === "ok" &&
            effect.document.version.text === "Synthetic iOS scheduled effect\n",
          "scheduled-export-effect",
        );
        await progress("schedule-background-selection");
        const occurrence = await wait(async () => {
          const { next, rule } = rowById(await listSchedules()) ?? {};
          return (
            rule?.kind === "interval" &&
            next - Date.now() >= 8000 && {
              due: next,
              followingDue: next + rule.seconds * 1000,
            }
          );
        }, "upcoming-activity");
        await progress("schedule-background-checkpoint");
        assert(
          (
            await file("create", {
              path: "ios-schedule-background.json",
              text: JSON.stringify(occurrence),
            })
          ).status === "saved",
          "activity-background-checkpoint",
        );
        await progress("schedule-foreground");
        const { due, foregroundSince } = await resumed("schedule");
        await progress("schedule-background-observe");
        const interval = occurrence.followingDue - occurrence.due;
        const lastMissed =
          due + Math.floor((foregroundSince - 1 - due) / interval) * interval;
        // iOS stops plugin executors in the background. Allow a full 30-second
        // scheduler reconciliation cycle before the usual observation deadline.
        await window.nativeSmokeWait.wait(
          async () => {
            const row = rowById(await listSchedules());
            const run = row?.runs.find(
              (entry) => !entry.manual && entry.due === lastMissed,
            );
            if (run && run.status !== "skipped") {
              stage = "schedule-background-ran";
              throw new Error(
                "An activity due in the background was not skipped",
              );
            }
            stage = row?.runVersion
              ? "schedule-background-observe"
              : "schedule-interval-version";
            return run?.status === "skipped" && row.runVersion;
          },
          "background-activity-skipped",
          { timeout: 60000, interval: 250 },
        );
        await progress("schedule-manual");
        await listSchedules({
          operation: "pause",
          plugin,
          schedule,
          paused: true,
        });
        const row = await wait(async () => {
          const current = rowById(await listSchedules());
          return (
            current?.paused &&
            current.runVersion &&
            !current.runningHere &&
            current
          );
        }, "activity-paused");
        await invoke("plugin_schedule_run_now", {
          scope,
          plugin,
          schedule,
          expectedVersion: row.runVersion,
        });
        await wait(
          async () => completed(rowById(await listSchedules()), true),
          "manual-export-completed",
        );
      } else {
        stage = "schedule-retained";
        const row = rowById(await listSchedules());
        assert(
          row?.paused && completed(row, false) && completed(row, true),
          "activity-history-retained",
        );
      }
    }
    if (info.phase === "exercise") {
      await progress("attachments");
      const text = await invoke("ai_attachment_put", {
        scope,
        mimeType: "text/plain",
        name: "ios-source.txt",
        bytes: Array.from(new TextEncoder().encode(info.textAttachment)),
      });
      const image = await invoke("ai_attachment_put", {
        scope,
        mimeType: "image/png",
        name: "ios-pixel.png",
        bytes: Array.from(atob(info.imageBase64), (character) =>
          character.charCodeAt(0),
        ),
      });
      stage = "references";
      assert(
        (
          await file("create", {
            path: "ios-reference.txt",
            text: info.referenceText,
          })
        ).status === "saved",
        "reference-source",
      );
      const captured = await file("captureReference", {
        path: "ios-reference.txt",
      });
      assert(
        captured.status === "ok" &&
          /^[a-f0-9]{40}$/.test(captured.reference.anchorRevision),
        "reference-captured",
      );
      await progress("conversation");
      await invoke("ai_create_conversation", {
        scope,
        id: conversation,
        title: "Native iOS smoke",
      });
      const initial = await invoke("ai_conversation_snapshot", args);
      const admitted = await invoke("ai_conversation_action", {
        ...args,
        generation: initial.generation,
        actionId: crypto.randomUUID(),
        action: {
          version: 1,
          type: "submit",
          input: {
            text: "Run the synthetic native iOS file and Worker checks.",
            attachments: [text, image],
            references: [captured.reference],
          },
          timestamp: Date.now(),
        },
      });
      assert(admitted.actionId, "admission-identity");
      await progress("model-refresh");
      const { config } = await invoke("ai_status", { scope });
      await invoke("ai_check_model_catalog", {
        scope,
        connectionId: config.connectionId,
      });
      await wait(async () => {
        const status = await invoke("ai_status", { scope });
        return (
          status.available &&
          status.selectedModel === "gpt-4.1-mini" &&
          status.catalog.models.includes("gpt-4o-mini")
        );
      }, "automatic-model-refresh");
    }
    if (info.shellWorker && info.phase === "exercise") {
      await progress("shell-background");
      await resumed("shell");
    }
    await progress("native-terminal");
    const terminal = await wait(async () => {
      const snapshot = await invoke("ai_conversation_snapshot", args);
      return (
        !snapshot.taskActive && snapshot.record.runtime?.runs.length && snapshot
      );
    }, "native-terminal");
    stage = "native-result";
    assert(
      !terminal.error &&
        terminal.record.version === 2 &&
        terminal.record.runtime.runs.at(-1).state === "completed",
      "native-result",
    );
    stage = "native-tools";
    const results = terminal.record.messages.filter(
      (message) => message.role === "toolResult",
    );
    const shellResults = results.filter(
      (message) => message.toolName === "shell",
    );
    assert(
      (shellResults.length === 0 || shellResults.length === 3) &&
        results.length === 3 + shellResults.length,
      "native-tools",
    );
    await verifySchedules();
    const executor = (request) => invoke("plugin_executor", { scope, request });
    const descriptor = async () => {
      const snapshot = await executor({ operation: "snapshot" });
      const found = snapshot.plugins.find(
        (plugin) => plugin.pluginId === "native-ios-worker",
      );
      assert(found, "native-service");
      return found;
    };
    async function startWorker(exportName, path, text) {
      const service = await descriptor();
      const running = executor({
        operation: "invoke",
        pluginId: service.pluginId,
        generation: service.generation,
        exportName,
        args: {},
      });
      const outcome = running.then(
        (value) => ({ value }),
        () => ({ rejected: true }),
      );
      await wait(async () => {
        const listing = await file("snapshot");
        if (!listing.snapshot?.entries.some((entry) => entry.path === path))
          return false;
        const result = await file("read", { path });
        return (
          result.status === "ok" &&
          result.document.version.text === text &&
          (await executor({ operation: "activity" })).runningActions > 0
        );
      }, "worker-running");
      return { outcome, service };
    }
    if (info.phase === "exercise") {
      await progress("worker-platform-probe");
      const pluginId = "portable-skill";
      const checkPlugin = (selection, check) =>
        invoke("plugin_changes_check", {
          scope,
          conversation: "00000000-0000-4000-8000-000000000001",
          runId: crypto.randomUUID(),
          toolCallId: crypto.randomUUID(),
          request: {
            operation: "check",
            changes: [selection],
            checks: [{ pluginId: selection.pluginId, ...check }],
          },
        });
      const checkSkill = (probePlatform, processes) =>
        checkPlugin(
          { pluginId, probePlatform },
          {
            processes,
            fixtures: { files: { "note.txt": "Test note" } },
            script: `
              assert.equal(plugin.skill('skill.md'), 'Sort by date.');
              assert.equal((await host.files.read('note.txt')).text, 'Test note');
            `,
          },
        );
      const unsupported = await checkSkill(true, [
        { executable: "/fixture/program", exitCode: 0, stdout: "", stderr: "" },
      ]);
      assert(
        unsupported.unavailableCapability === "process" && !unsupported.passed,
        "worker-platform-process",
      );
      const probe = await checkSkill(true);
      assert(
        probe.platformProbe === "ios" &&
          probe.passed &&
          probe.results[0].assertions === 2 &&
          !probe.checkId,
        "worker-platform-probe",
      );
      const blocked = await checkSkill(false);
      assert(
        blocked.platformMismatch?.[0].pluginId === pluginId && !blocked.passed,
        "worker-platform-still-restricted",
      );
      const worker = await descriptor();
      const path = "ios-worker-effect.txt";
      const before = (await file("read", { path })).document.version;
      assert(before.text === "Synthetic iOS Worker effect\n", "worker-effect");
      const trial = await checkPlugin(
        { pluginId: worker.pluginId },
        {
          fixtures: { files: { [path]: "Trial" } },
          script: `
            const path = 'ios-worker-effect.txt';
            assert.equal(await plugin.invokeExport('readEffect', {}), 'Trial');
            const original = await host.files.read(path);
            const saved = await host.files.write(path, 'Updated', original.revision);
            assert.equal(saved.isError, false);
            const edited = await host.files.edit({
              path, expectedRevision: saved.change.afterRevision,
              edits: [{oldText: 'Updated', newText: 'Edited'}],
            });
            assert.equal(edited.isError, false);
            assert.equal(await plugin.invokeExport('readEffect', {}), 'Edited');
          `,
        },
      );
      assert(trial.passed && trial.checkId, "worker-file-check");
      const after = (await file("read", { path })).document.version;
      assert(
        after.text === before.text && after.revision === before.revision,
        "worker-file-isolation",
      );
      await progress("worker-sign-in");
      const signIn = await executor({
        operation: "invoke",
        pluginId: worker.pluginId,
        generation: worker.generation,
        exportName: "signIn",
        args: {},
        userActivated: true,
      });
      assert(
        signIn.outcome === "completed" &&
          signIn.value === "native.plugins.oauthDeviceRequired",
        "worker-sign-in",
      );
      await progress("worker-enter");
      const { outcome } = await startWorker(
        "hang",
        "ios-worker-running.txt",
        "Synthetic Worker entered\n",
      );
      await progress("worker-stop");
      assert(window.nativeIOSCloseTrace, "close-trace-installed");
      window.nativeIOSCloseTrace.start();
      let stopped;
      try {
        stopped = await executor({ operation: "stop" });
      } catch (error) {
        window.nativeIOSCloseTrace.recordFailure(
          "plugin_executor",
          "stop",
          error,
        );
        throw error;
      } finally {
        window.nativeIOSCloseTrace.stop();
      }
      assert(stopped.runningActions === 0, "worker-drained");
      stage = "worker-outcome";
      const ended = await outcome;
      assert(
        ended.rejected || ended.value.outcome !== "completed",
        "worker-interrupted",
      );
      stage = "worker-idle";
      assert(
        (await executor({ operation: "activity" })).runningActions === 0,
        "worker-idle",
      );
      stage = "references";
      assert(
        (
          await file("rename", {
            path: "ios-reference.txt",
            destination: "ios-reference-moved.txt",
          })
        ).status === "ok",
        "reference-moved",
      );
      stage = "presentation";
      await showConversation(retained.record.title);
      const pendingToggle = await wait(
        () =>
          document.querySelector(
            '.chat-pane .pending-toggle[aria-expanded="false"]',
          ),
        "migration-pending-control",
      );
      pendingToggle.click();
      await wait(() => {
        const pane = document.querySelector(".chat-pane");
        const draft = pane?.querySelector(".chat-composer textarea");
        const queued = pane?.querySelector(".pending-preview");
        return (
          draft?.getClientRects().length &&
          draft.value === retained.record.draft &&
          pane.textContent.includes("Retained synthetic message") &&
          queued?.getClientRects().length &&
          queued.textContent.trim() === "Retained queued input"
        );
      }, "migration-conversation-presentation");
      await closeInactiveWorkspace();
      await progress("workspace-close");
      const closeArgs = { scope, conversation: `${conversation}-close` };
      let closing, pendingList;
      if (info.shellWorker) {
        await invoke("ai_create_conversation", {
          scope,
          id: closeArgs.conversation,
          title: "Shell close",
        });
        await progress("workspace-close-snapshot");
        const initial = await invoke("ai_conversation_snapshot", closeArgs);
        await progress("workspace-close-submit");
        await invoke("ai_conversation_action", {
          ...closeArgs,
          generation: initial.generation,
          actionId: crypto.randomUUID(),
          action: {
            version: 1,
            type: "submit",
            input: {
              text: "Synthetic shell workspace close",
              attachments: [],
              references: [],
            },
            timestamp: Date.now(),
          },
        });
        await progress("workspace-close-shell-ready");
        await wait(
          () => invoke("mobile_smoke_shell_close_ready"),
          "close-shell-writing",
        );
        // The list refresh waits for coordinated storage until the shell releases its write.
        pendingList = invoke("ai_conversations", { scope }).then(
          (rows) => rows.some((row) => row.id === closeArgs.conversation),
          () => false,
        );
      } else {
        closing = await startWorker(
          "hangClose",
          "ios-worker-closing.txt",
          "Synthetic closing Worker entered\n",
        );
      }
      const closeDialog = async () => {
        assert(
          !(await invoke("workspace_action", { action: "close", id: scope })),
          "close-must-wait",
        );
        return wait(
          () =>
            document.querySelector(
              'dialog[open][aria-labelledby="close-ai-title"]',
            ),
          "close-dialog",
        );
      };
      assert(window.nativeIOSCloseTrace, "close-trace-installed");
      window.nativeIOSCloseTrace.start();
      await progress("workspace-close-dialog");
      const workspaceShell = document.querySelector(".app-shell");
      assert(workspaceShell, "close-workspace-visible");
      const cancelling = await closeDialog();
      await progress("workspace-close-cancel");
      cancelling.querySelectorAll("button")[0].click();
      await wait(
        () =>
          !document.querySelector(
            'dialog[open][aria-labelledby="close-ai-title"]',
          ),
        "cancel-close",
      );
      const activity = await window.nativeSmokeWait.invoke("plugin_executor", {
        scope,
        request: { operation: "activity" },
      });
      if (info.shellWorker)
        assert(activity.runningActions === 0, "shell-is-not-a-plugin-worker");
      else assert(activity.runningActions > 0, "cancel-kept-worker");
      await progress("workspace-close-confirm-dialog");
      const aborting = await closeDialog();
      await progress("workspace-close-drain");
      assert(workspaceShell.isConnected, "cancel-kept-workspace");
      aborting.querySelectorAll("button")[1].click();
      // A native snapshot takes the registry lock needed by the abort commands.
      await wait(
        async () =>
          !workspaceShell.isConnected &&
          !(await invoke("workspace_snapshot")).open.some(
            (entry) => entry.id === scope,
          ),
        "workspace-closed",
      );
      if (pendingList) assert(await pendingList, "close-list-refreshed");
      if (closing) {
        const closedWorker = await closing.outcome;
        assert(
          closedWorker.rejected || closedWorker.value.outcome !== "completed",
          "close-drained-worker",
        );
      }
      await progress("workspace-close-authority");
      let refused = false;
      try {
        await invoke("ai_conversation_snapshot", args);
      } catch {
        refused = true;
      }
      assert(refused, "closed-workspace-authority");
      await progress("workspace-reopen");
      await invoke("workspace_action", { action: "open", id: scope });
      assert((await opened()).id === scope, "reopened-identity");
      if (info.shellWorker) {
        const closed = await invoke("ai_conversation_snapshot", closeArgs);
        assert(
          !closed.taskActive &&
            closed.record.runtime?.runs.at(-1)?.state !== "completed",
          "close-drained-shell",
        );
      }
      const reopened = await invoke("ai_conversation_snapshot", args);
      assert(
        reopened.generation !== terminal.generation &&
          !reopened.taskActive &&
          !reopened.error,
        "reopened-owner",
      );
      refused = false;
      try {
        await invoke("ai_conversation_action", {
          ...args,
          generation: terminal.generation,
          actionId: crypto.randomUUID(),
          action: {
            version: 1,
            type: "draft",
            expected: { text: "", attachments: [], references: [] },
            input: {
              text: "Stale generation must not mutate",
              attachments: [],
              references: [],
            },
          },
        });
      } catch {
        refused = true;
      }
      assert(refused, "reopened-generation-authority");
      assert(
        (await executor({ operation: "activity" })).runningActions === 0,
        "reopened-worker-idle",
      );
    }
    stage = "attachments";
    const history = await invoke("ai_conversation_history", {
      ...args,
      before: null,
      limit: 128,
    });
    const submitted = history.entries.find(
      (entry) => entry.type === "message" && entry.data.input,
    );
    assert(
      submitted?.data.input.attachments.length === 2 &&
        submitted.data.input.references.length === 1,
      "retained-input",
    );
    for (const [index, expected] of [
      [0, Array.from(new TextEncoder().encode(info.textAttachment))],
      [
        1,
        Array.from(atob(info.imageBase64), (character) =>
          character.charCodeAt(0),
        ),
      ],
    ]) {
      const attachment = submitted.data.input.attachments[index];
      const read = await invoke("ai_attachment_read", {
        scope,
        id: attachment.id,
      });
      assert(
        sameIdentity(read.reference, attachment) &&
          JSON.stringify(read.bytes) === JSON.stringify(expected),
        "retained-attachment-bytes",
      );
    }
    stage = "references";
    const reference = submitted.data.input.references[0];
    const resolved = await file("resolveReference", { reference });
    assert(
      resolved.status === "ok" &&
        resolved.document.path === "ios-reference-moved.txt" &&
        resolved.document.version.text === info.referenceText &&
        sameIdentity(resolved.reference, reference),
      "retained-reference",
    );
    stage = "presentation";
    async function showConversation(title = terminal.record.title) {
      if (
        !document.querySelector(".conversation-destination")?.getClientRects()
          .length
      ) {
        const navigation = [
          ...document.querySelectorAll(
            "button.open-navigation, button.files-navigation",
          ),
        ].find((button) => button.getClientRects().length);
        navigation?.click();
      }
      const workspaceMenu = await wait(
        () =>
          [...document.querySelectorAll("button.workspace-menu")].find(
            (button) => button.getClientRects().length,
          ),
        "workspace-context-control",
      );
      workspaceMenu.click();
      await wait(
        () =>
          [
            ...document.querySelectorAll(
              '.workspace-actions .current-workspace[aria-current="true"]',
            ),
          ].some(
            (item) =>
              item.getClientRects().length &&
              item
                .querySelector('[data-localization-content="user"]')
                ?.textContent.trim() === info.workspaceName,
          ),
        "visible-workspace-context",
      );
      workspaceMenu.click();
      await wait(
        () =>
          ![
            ...document.querySelectorAll(
              '.workspace-actions .current-workspace[aria-current="true"]',
            ),
          ].some((item) => item.getClientRects().length),
        "workspace-context-dismissed",
      );
      const destination = await wait(
        () =>
          [...document.querySelectorAll(".conversation-destination")].find(
            (button) =>
              button.getClientRects().length &&
              button
                .querySelector(".conversation-title")
                ?.textContent.trim() === title,
          ),
        "conversation-navigation",
      );
      destination.click();
      await wait(
        () => document.querySelector(".chat-pane .messages"),
        "conversation-presentation",
      );
    }
    await showConversation();
    for (const toggle of document.querySelectorAll(
      '.work-history-toggle[aria-expanded="false"]',
    ))
      toggle.click();
    const presentedImage = await wait(
      () => document.querySelector(".chat-pane .chat-image img"),
      "attachment-image",
    );
    presentedImage.scrollIntoView({ block: "center" });
    await wait(() => {
      const image = document.querySelector(".chat-pane .chat-image img");
      return (
        image?.complete &&
        image.naturalWidth === 1 &&
        image.naturalHeight === 1 &&
        image.getClientRects().length &&
        document
          .querySelector(".chat-pane")
          .textContent.includes(info.textAttachment.trim())
      );
    }, "attachment-presentation");
    const referenceButton = await wait(
      () =>
        [
          ...document.querySelectorAll(".submitted-references .reference-open"),
        ].find((button) => button.textContent.includes(reference.path)),
      "reference-presentation",
    );
    referenceButton.click();
    await wait(
      () =>
        document
          .querySelector(".files-pane .document-location h3")
          ?.textContent.trim() === "ios-reference-moved.txt" &&
        (document
          .querySelector(".files-pane .text-document")
          ?.textContent.includes(info.referenceText.trim()) ||
          document
            .querySelector(".files-pane .source-text")
            ?.value.includes(info.referenceText.trim())),
      "reference-navigation",
    );
    const insetProbe = document.createElement("div");
    insetProbe.style.cssText =
      "position: fixed; height: var(--app-safe-area-bottom, env(safe-area-inset-bottom, 0px));";
    document.body.append(insetProbe);
    const bottomInset = insetProbe.getBoundingClientRect().height;
    insetProbe.remove();
    const documentPane = document.querySelector(".files-pane .document-pane");
    const appBottom = document
      .getElementById("app")
      .getBoundingClientRect().bottom;
    assert(
      Math.abs(documentPane.getBoundingClientRect().bottom - appBottom) < 1 &&
        Math.abs(
          parseFloat(getComputedStyle(documentPane).borderBlockEndWidth) -
            bottomInset,
        ) < 1,
      "file-surface-bottom-inset",
    );
    await showConversation();
    stage = "worker-readback";
    const service = await descriptor();
    const readback = await executor({
      operation: "invoke",
      pluginId: service.pluginId,
      generation: service.generation,
      exportName: "readEffect",
      args: {},
    });
    assert(
      readback.outcome === "completed" &&
        readback.value === "Synthetic iOS Worker effect\n",
      "worker-restart",
    );
    stage = "worker-platform-probe";
    assert(
      !document.querySelector(".device-setup[open]"),
      "plugin-setup-obscures-workspace",
    );
    if (info.duo) {
      await progress("duo-split");
      await showConversation(retained.record.title);
      const visible = (selector) =>
        [...document.querySelectorAll(selector)].filter(
          (element) => element.getClientRects().length,
        );
      const click = async (selector) =>
        (await wait(() => visible(selector)[0], selector)).click();
      const pane = ".pane-tile";
      const field = ".chat-composer textarea";
      const menuItem = async (...labels) =>
        (
          await wait(
            () =>
              visible('[popover]:popover-open [role="menuitem"]').find((item) =>
                labels.includes(item.textContent.trim()),
              ),
            labels[0],
          )
        ).click();
      await wait(
        () =>
          visible(field).length === 1 &&
          visible(".mobile-tab-trigger").length === 1,
        "outer display",
      );
      await click(".tab-header .tab-actions-trigger");
      await menuItem("Pane layout", "Bereichsanordnung");
      await menuItem("Add pane to the right", "Bereich rechts hinzufügen");
      await wait(
        () => visible(".pane-pager button").length === 2,
        "second pane",
      );
      await click(".pane-pager button:not([aria-current])");
      const text = retained.record.draft;
      const draft = await wait(
        () => visible(field).find((input) => input.value === text),
        "original chat",
      );
      const chat = draft.closest(pane);
      draft.focus();
      draft.setSelectionRange(0, Math.min(4, text.length));
      insetProbe.style.height = "env(safe-area-inset-top, 0px)";
      document.body.append(insetProbe);
      const clearStatusArea = () => {
        const header = visible(".tab-header")[0];
        if (!header) return false;
        const top = insetProbe.getBoundingClientRect().height;
        if (top === 0) return true;
        const [width, start, end, barTop] = (
          document.documentElement.dataset.displayBar ?? ""
        )
          .split(":")
          .map(Number);
        const box = header.getBoundingClientRect();
        const controls = visible(".tab-header button");
        return (
          width === innerWidth &&
          box.top < top &&
          box.top >= barTop &&
          box.bottom >= top &&
          controls.length > 0 &&
          controls.every((button) => {
            const rect = button.getBoundingClientRect();
            return rect.left >= start && rect.right <= end;
          })
        );
      };
      const waitForPose = async (checkpoint, reached) => {
        await progress(checkpoint);
        await wait(reached, checkpoint, 60000);
      };
      const innerDisplay = () => innerWidth >= 660;
      const flat = () =>
        document.documentElement.dataset.displayDivision === "flat" &&
        clearStatusArea() &&
        visible(pane).length === 2 &&
        visible(".layout-divider").length === 1 &&
        visible(field)[0] === draft;
      await waitForPose("duo-open", innerDisplay);
      await wait(flat, "open workspace");
      const sibling = visible(pane).find((item) => item !== chat);
      await waitForPose("duo-book", () =>
        document.documentElement.dataset.displayDivision?.startsWith("x:"),
      );
      await wait(() => {
        const [axis, start, end] = (
          document.documentElement.dataset.displayDivision ?? ""
        ).split(":");
        return (
          axis === "x" &&
          clearStatusArea() &&
          visible(pane).length === 2 &&
          visible(".layout-divider").length === 0 &&
          Math.abs(chat.getBoundingClientRect().right - Number(start)) < 1 &&
          Math.abs(sibling.getBoundingClientRect().left - Number(end)) < 1
        );
      }, "workspace around fold");
      await waitForPose("duo-close", () => !innerDisplay());
      await wait(
        () =>
          visible(pane).length === 1 &&
          visible(pane)[0] === chat &&
          visible(".pane-pager").length === 1 &&
          innerWidth < 660,
        "folded chat",
      );
      await waitForPose("duo-restore", innerDisplay);
      await wait(flat, "restored workspace");
      assert(
        visible(pane).includes(sibling) &&
          draft.value === text &&
          draft.selectionStart === 0 &&
          draft.selectionEnd === Math.min(4, text.length),
        "retained panes",
      );
      await progress("duo-menus");
      const reachable = (element) => {
        if (!element) return false;
        const { x, y, width, height } = element.getBoundingClientRect();
        return element.contains(
          document.elementFromPoint(x + width / 2, y + height / 2),
        );
      };
      const checkMenu = async (selector) => {
        const button = await wait(
          () => visible(selector).find(reachable),
          selector,
        );
        button.click();
        await wait(() => {
          const menu = button.popoverTargetElement;
          return (
            menu?.matches(":popover-open") &&
            menu.getBoundingClientRect().top >=
              insetProbe.getBoundingClientRect().height &&
            reachable(menu.querySelector('[role="menuitem"]:not(:disabled)'))
          );
        }, selector);
        button.click();
        await wait(
          () => !button.popoverTargetElement?.matches(":popover-open"),
          selector,
        );
      };
      await click(".tab-header .new-tab");
      await wait(
        () =>
          visible(".tab-header .pane-options-trigger").length === 1 &&
          clearStatusArea(),
        "single pane controls",
      );
      await checkMenu(".tab-header .tab-actions-trigger");
      await checkMenu(".tab-header .pane-options-trigger");
      await click(".tab-header .open-navigation");
      const workspace = ".navigation-drawer .workspace-menu";
      await checkMenu(workspace);
      const top = insetProbe.getBoundingClientRect().height;
      const start = Number(
        document.documentElement.dataset.displayBar?.split(":")[1],
      );
      const brand = visible(workspace)[0].getBoundingClientRect();
      if (top > 0 && start <= brand.left)
        assert(brand.bottom <= top, "raised drawer");
      insetProbe.remove();
      await progress("duo-verified");
    }
    await progress("diagnostics");
    const scriptIncident = async () => {
      const { incidents } = await invoke("diagnostic_incidents_snapshot");
      return incidents.find(({ source }) => source === "script");
    };
    if (info.phase === "exercise") {
      assert(
        !(await invoke("model_failure_snapshot")),
        "capture-off-by-default",
      );
      await invoke("model_failure_set", { enabled: true });
      const previous = (await scriptIncident())?.latestOccurrenceId;
      window.dispatchEvent(
        new ErrorEvent("error", { error: new Error("Synthetic failure") }),
      );
      await wait(async () => {
        const incident = await scriptIncident();
        return incident && incident.latestOccurrenceId !== previous;
      }, "recorded-script-incident");
      const { details } = await invoke("diagnostic_report_preview");
      assert(
        details.platform === "ios" &&
          details.incidents.some(({ source }) => source === "script") &&
          !JSON.stringify(details).includes("Synthetic failure"),
        "diagnostic-report-preview",
      );
      await invoke("smoke_unavailable_restore");
    } else {
      assert(await scriptIncident(), "retained-script-incident");
      assert(await invoke("model_failure_snapshot"), "retained-model-capture");
      await invoke("model_failure_set", { enabled: false });
      assert(!(await invoke("model_failure_snapshot")), "capture-disabled");
    }
    await progress("verify");
    window.nativeIOSCloseTrace?.stop();
    await invoke("mobile_smoke_finish", {
      scope,
      failure: null,
      ipcTrace: window.nativeIOSCloseTrace?.snapshot(),
    });
  } catch (error) {
    window.nativeIOSCloseTrace?.stop();
    await invoke("mobile_smoke_finish", {
      scope: null,
      failure:
        stage === "native-terminal" && error?.name === "NativeSmokeTimeout"
          ? "native-terminal-timeout"
          : stage,
      ipcTrace: window.nativeIOSCloseTrace?.snapshot(),
    });
  }
})();
