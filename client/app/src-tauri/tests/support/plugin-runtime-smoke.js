window.nativeScheduleSmoke = (scope) => {
  const { invoke, wait } = window.nativeSmokeWait;
  const fixture = (operation) =>
    invoke("smoke_plugin_runtime_source", { scope, operation });
  const count = async () => Number(await fixture("scheduledResult"));
  const snapshot = (request) => invoke("plugin_schedules", { scope, request });
  const find = (snapshot) =>
    snapshot.schedules.find(
      ({ plugin, id }) => plugin === "native-schedule" && id === "record-run",
    );
  const findCanary = (snapshot) =>
    snapshot.schedules.find(
      ({ plugin, id }) =>
        plugin === "native-schedule-helper" && id === "canary",
    );
  const schedule = async () => find(await snapshot({ operation: "list" }));
  const ready = () =>
    wait(async () => {
      const result = await snapshot({ operation: "list" });
      const row = find(result);
      return (
        row?.runVersion && row.devices.includes(result.currentDevice) && row
      );
    }, "The recurring schedule did not become available");
  const target = ({ plugin, id }) => ({ plugin, schedule: id });
  const pause = async (paused) =>
    find(
      await snapshot({
        operation: "pause",
        ...target(await ready()),
        paused,
      }),
    );
  const start = ({ runVersion, ...row }) =>
    invoke("plugin_schedule_run_now", {
      scope,
      ...target(row),
      expectedVersion: runVersion,
    });
  const rejected = async (row, reason) => {
    let error;
    try {
      await start(row);
    } catch (caught) {
      error = String(caught);
    }
    if (error !== reason)
      throw new Error(`Unexpected manual start result: ${error ?? "accepted"}`);
  };
  const hold = async (row) => {
    await fixture("holdSchedule");
    await start(row);
    try {
      return await wait(async () => {
        const current = await schedule();
        const run = current?.runs.find((run) => run.manual);
        if (run && run.status !== "running")
          throw new Error(
            `The manual run settled as ${run.status} before entering the gate`,
          );
        return (
          current?.runningHere &&
          run &&
          (await fixture("scheduleGate")) === "entered" &&
          run
        );
      }, "The manual export did not reach its execution gate");
    } catch (error) {
      const row = await schedule();
      throw new Error(
        `${String(error)} (active: ${!!row?.runningHere}, gate: ${await fixture("scheduleGate")})`,
        { cause: error },
      );
    }
  };
  async function releaseHeld() {
    const { plugins } = await invoke("plugin_executor", {
      scope,
      request: { operation: "snapshot" },
    });
    const service = plugins.find(
      ({ pluginId }) => pluginId === "native-schedule",
    );
    if (!service) throw new Error("The held schedule service is unavailable");
    const result = await invoke("plugin_executor", {
      scope,
      request: {
        operation: "invoke",
        pluginId: service.pluginId,
        exportName: "releaseRun",
        args: {},
        generation: service.generation,
      },
    });
    if (result.outcome !== "completed" || result.value !== true)
      throw new Error("The held schedule service could not be released");
  }
  async function pauseAndDrain() {
    await pause(true);
    return wait(async () => {
      const row = await schedule();
      return row?.paused && row.runVersion && !row.runningHere && row;
    }, "The schedule did not pause and become idle");
  }
  return {
    async checkRuns() {
      await fixture("prepareSchedule");
      await wait(
        async () =>
          (await schedule())?.runs.some(({ status }) => status === "completed"),
        "The scheduled export did not finish independently of its view",
      );
      const paused = await pauseAndDrain();
      const before = await count();
      if (!(before > 0))
        throw new Error("The scheduled export did not write its result");
      const held = await hold(paused);
      const duringPause = await schedule();
      if (!duringPause?.paused || duringPause.next !== null)
        throw new Error("Starting the manual run resumed the paused schedule");
      await rejected(paused, "native.scheduling.alreadyRunning");
      const { next: due } = await pause(false);
      if (!due)
        throw new Error("Resuming did not retain an upcoming occurrence");
      await wait(async () => {
        const canary = findCanary(await snapshot({ operation: "list" }));
        return canary?.runs.some(
          (run) => run.due >= due && run.status === "completed",
        );
      }, "The scheduler did not complete a canary occurrence while the manual run was held");
      const overlap = await schedule();
      if (
        !overlap.runningHere ||
        overlap.runs.some((run) => !run.manual && run.due >= due) ||
        (await count()) !== before
      )
        throw new Error("The due occurrence overlapped the manual run");
      await snapshot({
        operation: "pause",
        plugin: "native-schedule-helper",
        schedule: "canary",
        paused: true,
      });
      await wait(async () => {
        const canary = findCanary(await snapshot({ operation: "list" }));
        return canary?.paused && !canary.runningHere;
      }, "The scheduler canary did not pause and become idle");
      await releaseHeld();
      await wait(async () => {
        const row = await schedule();
        const manual = row?.runs.find(
          (run) => run.manual && run.position === held.position,
        );
        if (
          manual &&
          manual.status !== "running" &&
          manual.status !== "completed"
        )
          throw new Error(`The held manual run settled as ${manual.status}`);
        return manual?.status === "completed";
      }, "The released manual run did not complete");
      await wait(async () => {
        const automatic = (await schedule())?.runs.find(
          (run) => !run.manual && run.due === due,
        );
        if (
          automatic &&
          automatic.status !== "running" &&
          automatic.status !== "completed"
        )
          throw new Error(
            `The waiting automatic run settled as ${automatic.status}`,
          );
        return automatic?.status === "completed";
      }, "The waiting automatic occurrence did not run");

      let stale = await pauseAndDrain();
      const after = await count();
      if (
        stale.runs.filter((run) => run.manual).length !== 1 ||
        after < before + 2
      )
        throw new Error(
          "The manual and automatic runs did not each record their result",
        );
      for (const change of ["replaceSchedule", "replaceScheduleDependency"]) {
        await fixture(change);
        const replacement = await wait(async () => {
          const row = await schedule();
          return row?.runVersion && row.runVersion !== stale.runVersion && row;
        }, "The replacement schedule revision did not become available");
        await rejected(stale, "native.scheduling.changed");
        if (
          (await count()) !== after ||
          (await schedule()).runningHere ||
          !replacement.paused
        )
          throw new Error(
            "A stale start executed the replacement or changed the pause state",
          );
        stale = replacement;
      }
    },
    async interrupt(install) {
      if (install) await fixture("prepareSchedule");
      await hold(await pauseAndDrain());
    },
    async checkInterrupted() {
      const row = await ready();
      const interrupted = row.runs.find((run) => run.manual);
      if (!row.paused || row.runningHere || interrupted?.status !== "unknown")
        throw new Error("The interrupted manual run did not reopen as unknown");
      const before = await count();
      await fixture("releaseSchedule");
      const deadline = Date.now() + 1200;
      await wait(async () => {
        const latest = (await schedule())?.runs.find((run) => run.manual);
        if (
          latest?.position !== interrupted.position ||
          latest.status !== "unknown" ||
          (await count()) !== before
        )
          throw new Error("The interrupted manual run was replayed");
        return Date.now() >= deadline;
      }, "The interrupted manual run was not retained");
    },
  };
};

window.runPluginRuntimeSmoke = async () => {
  const { invoke, wait } = window.nativeSmokeWait;
  const phase = await invoke("smoke_phase");
  if (!phase.pluginDrafts) return;
  const { current } = await invoke("workspace_snapshot");
  const request = (request) =>
    invoke("plugin_runtime", { scope: current.id, request });
  if (!phase.restart) {
    await invoke("smoke_plugin_runtime_source", { scope: current.id });
    let error;
    try {
      await request({ operation: "load", pluginId: "native-counter" });
    } catch (caught) {
      error = String(caught);
    }
    if (
      error !== "native.plugins.recoveryBlocked" ||
      window.nativePluginInitializations
    ) {
      throw new Error("Recovery allowed an enabled plugin to execute");
    }
    await invoke("smoke_progress", { stage: "plugin-runtime-suppressed" });
    return;
  }
  await wait(
    () => window.nativePluginOpen,
    "The enabled plugin UI did not load",
  );
  await wait(async () => {
    try {
      return await window.nativePluginOpen("native-counter:counter");
    } catch (error) {
      if (String(error).includes("layoutHost.viewUnavailable")) return false;
      throw error;
    }
  }, "The plugin view was not registered");
  const counter = () =>
    document.querySelector('[data-native-plugin="counter"]');
  await wait(counter, "The plugin counter did not mount");
  await wait(
    () => counter()?.querySelector("output").textContent === "0",
    "The plugin counter did not initialize independently",
  );
  counter().querySelector("button").click();
  await wait(
    () => counter()?.querySelector("output").textContent === "1",
    "The compiled plugin template did not react to interaction",
  );
  await window.nativePluginOpen("native-counter:settings");
  await wait(
    () => document.querySelector('[data-native-plugin="settings"]'),
    "Plugin settings did not mount",
  );
  await window.nativePluginOpen("native-counter:counter");
  await wait(
    () => counter()?.querySelector("output").textContent === "1",
    "Navigation discarded workspace plugin state",
  );
  if (window.nativePluginInitializations !== 1)
    throw new Error("View navigation reinitialized the plugin");
  let listing = await request({ operation: "list" });
  if (
    !listing.plugins.some(
      (plugin) => plugin.id === "native-counter" && plugin.enabled,
    ) ||
    !listing.plugins.some(
      (plugin) => plugin.id === "native-review" && !plugin.enabled,
    )
  ) {
    throw new Error("Plugin enabled state was not retained independently");
  }
  const runtime = await window.nativePluginRuntime(current.id);
  async function unavailableInitializers() {
    const pending = [];
    async function bounded(operation, milliseconds, message) {
      let timer;
      const work = Promise.resolve().then(operation);
      pending.push(work);
      try {
        return await Promise.race([
          work,
          new Promise((_, reject) => {
            timer = setTimeout(() => reject(new Error(message)), milliseconds);
          }),
        ]);
      } finally {
        clearTimeout(timer);
      }
    }
    const fixture = (operation) =>
      invoke("smoke_plugin_runtime_source", { scope: current.id, operation });
    const snapshot = (milliseconds) =>
      bounded(
        () =>
          invoke(
            "plugin_executor",
            {
              scope: current.id,
              request: { operation: "snapshot" },
            },
            { timeout: milliseconds },
          ),
        milliseconds,
        "Unavailable service initialization blocked the native snapshot",
      );
    function healthy(snapshot) {
      const service = snapshot.plugins.find(
        (plugin) => plugin.pluginId === "native-counter",
      );
      if (
        !service ||
        service.tools.length !== 1 ||
        !service.exports.includes("readCount")
      )
        throw new Error("A failed initializer hid the healthy native service");
      return service;
    }
    function warning(snapshot, id) {
      if (snapshot.plugins.some((plugin) => plugin.pluginId === id))
        throw new Error(
          "An unavailable initializer returned a healthy descriptor",
        );
      const row = snapshot.unavailable?.find(
        (plugin) => plugin.pluginId === id,
      );
      if (
        !row ||
        row.reason !== "initializationUnavailable" ||
        typeof row.pluginName !== "string" ||
        typeof row.error !== "string" ||
        (row.incarnation !== undefined && typeof row.incarnation !== "string")
      )
        throw new Error("The native initialization warning was missing");
      return row;
    }
    async function read(service) {
      const result = await bounded(
        () =>
          invoke("plugin_executor", {
            scope: current.id,
            request: {
              operation: "invoke",
              pluginId: service.pluginId,
              exportName: "readCount",
              args: {},
              generation: service.generation,
            },
          }),
        5000,
        "A failed initializer blocked a healthy native export",
      );
      if (result.outcome !== "completed" || result.value !== 1)
        throw new Error("The healthy native export lost its retained state");
    }
    await invoke("smoke_progress", {
      stage: "plugin-runtime-initialization-start",
    });
    let retained;
    try {
      await fixture("prepareFailedInitializer");
      const first = await snapshot(15000);
      const failure = warning(first, "native-failing-init");
      if (failure.error !== "plugins.checkFailed")
        throw new Error(
          "The throwing service did not report its initial failure",
        );
      const initial = healthy(first);
      await read(initial);
      await fixture("prepareHungInitializer");
      const timedOut = await snapshot(45000);
      const hung = warning(timedOut, "native-hung-init");
      if (
        JSON.stringify(warning(timedOut, "native-failing-init")) !==
        JSON.stringify(failure)
      )
        throw new Error(
          "An unchanged throwing initializer was evaluated again",
        );
      await read(healthy(timedOut));
      const cached = await snapshot(2000);
      if (
        JSON.stringify(warning(cached, "native-failing-init")) !==
          JSON.stringify(failure) ||
        JSON.stringify(warning(cached, "native-hung-init")) !==
          JSON.stringify(hung) ||
        healthy(cached).generation !== initial.generation
      )
        throw new Error(
          "Repeated capture restarted a failed or healthy generation",
        );
      await read(healthy(cached));
      retained = initial;
    } finally {
      if (!retained) {
        await bounded(
          () =>
            invoke("plugin_executor", {
              scope: current.id,
              request: { operation: "stop" },
            }),
          5000,
          "Initialization workers did not stop",
        );
        const outstanding = pending.slice();
        await bounded(
          () => Promise.allSettled(outstanding),
          5000,
          "Initialization requests did not settle after native stop",
        );
      }
      await fixture("clearFailedInitializers");
    }
    await read(retained);
    await invoke("smoke_progress", {
      stage: "plugin-runtime-initialization-complete",
    });
  }
  await unavailableInitializers();
  await runtime.refresh(undefined, true);
  await wait(
    () => counter()?.querySelector("output").textContent === "1",
    "Removing failed initializers reset the healthy counter view",
  );
  listing = await request({ operation: "list" });
  async function disableHeldRoot(stop) {
    const service = await window.nativePluginService(
      current.id,
      "native-counter",
    );
    if (service.descriptor.tools.length !== 1)
      throw new Error("The native counter tool was unavailable");
    let work, disabling;
    let workSettled = false,
      workErrorCode,
      lastDisable;
    const safeCode = (error) => {
      const code = typeof error === "string" ? error : error?.message;
      return typeof code === "string" &&
        /^(native|plugins)\.[A-Za-z0-9.]{1,150}$/.test(code)
        ? code
        : undefined;
    };
    try {
      const invocation = crypto.randomUUID();
      work = service.invoke(stop ? "hang" : "hold", { invocation }).then(
        () => ({ completed: true }),
        (error) => ({ completed: false, error }),
      );
      void work.then((result) => {
        workSettled = true;
        workErrorCode = safeCode(result.error);
      });
      await wait(
        async () =>
          (await invoke("smoke_plugin_runtime_source", {
            scope: current.id,
            operation: "invocationEntered",
          })) === invocation,
        "The native service invocation did not enter its export",
      );
      disabling = runtime.setEnabled("native-counter", false);
      void disabling.catch(() => undefined);
      try {
        await wait(async () => {
          const pending = runtime.state.disabling;
          if (pending?.phase !== "waiting") return false;
          const snapshot = await invoke("plugin_disable", {
            scope: current.id,
            request: { operation: "status", id: pending.id },
          });
          lastDisable = snapshot;
          return (
            snapshot.phase === "waiting" &&
            snapshot.runningActions.some(
              (action) =>
                action.pluginId === "native-counter" && action.count >= 1,
            )
          );
        }, "Disabling did not wait for the actual native service");
      } catch (error) {
        const currentListing = await request({ operation: "list" });
        throw new Error(
          `${String(error)} ${JSON.stringify({
            frontendPhase: runtime.state.disabling?.phase,
            frontendError: safeCode(runtime.state.disabling?.error),
            backendPhase: lastDisable?.phase,
            backendError: safeCode(lastDisable?.error),
            rootCounts: lastDisable?.runningActions
              ?.filter((action) => action.pluginId === "native-counter")
              .map((action) => action.count),
            workSettled,
            workErrorCode,
            listingRevisionMatchesOriginal:
              currentListing.revision === listing.revision,
          })}`,
          { cause: error },
        );
      }
      if (stop) await runtime.stopDisabling();
      else {
        await runtime.cancelDisable();
        if (runtime.state.disabling?.phase !== "cancelled")
          throw new Error("Cancelling disabling was not acknowledged");
        let settled = false;
        work.then(() => {
          settled = true;
        });
        await Promise.resolve();
        if (settled)
          throw new Error("Cancelling disabling stopped native work");
        await service.invoke("release", {});
      }
      const [result] = await Promise.all([work, disabling]);
      if (stop ? result.completed : !result.completed)
        throw new Error("The native invocation returned an unexpected outcome");
      const durable = await request({ operation: "list" });
      const enabled = durable.plugins.find(
        (plugin) => plugin.id === "native-counter",
      )?.enabled;
      if (stop) {
        const activity = await invoke("plugin_executor", {
          scope: current.id,
          request: { operation: "activity" },
        });
        if (
          enabled !== false ||
          activity.runningActions !== 0 ||
          runtime.state.disabling?.phase !== "disabled"
        )
          throw new Error(
            "Stopping a hung worker did not drain and durably disable it",
          );
      } else if (enabled !== true || durable.revision !== listing.revision)
        throw new Error("Cancelled disabling changed durable plugin state");
    } finally {
      if (["starting", "waiting"].includes(runtime.state.disabling?.phase))
        await runtime.cancelDisable().catch(() => undefined);
      await invoke("plugin_executor", {
        scope: current.id,
        request: { operation: "stop" },
      });
      await Promise.allSettled([work, disabling]);
    }
  }
  await disableHeldRoot(false);
  await disableHeldRoot(true);
  await runtime.setEnabled("native-counter", true);
  const restored = await request({ operation: "list" });
  if (
    !restored.plugins.some(
      (plugin) => plugin.id === "native-counter" && plugin.enabled,
    ) ||
    runtime.state.plugins.find((plugin) => plugin.id === "native-counter")
      ?.status !== "loaded"
  )
    throw new Error("Re-enabling did not restore the counter runtime");
  await wait(
    () => counter()?.querySelector("output").textContent === "0",
    "The re-enabled counter did not finish its initial service read",
  );
  const original = listing.plugins.find(
    (plugin) => plugin.id === "native-counter",
  );
  const fixture = (operation) =>
    invoke("smoke_plugin_runtime_source", {
      scope: current.id,
      operation,
    });
  await fixture("remove");
  await wait(
    async () =>
      !(await request({ operation: "list" })).plugins.some(
        (plugin) => plugin.id === "native-counter",
      ) && !counter(),
    "External plugin removal did not reach the live runtime",
  );
  const management = () => document.querySelector(".plugins-action");
  await wait(management, "Plugin management action is unavailable");
  management().click();
  const card = () =>
    document.querySelector('[data-plugin-id="native-counter"]');
  await wait(
    () => document.querySelector('[data-plugin-id="native-review"]'),
    "Plugin management did not open",
  );
  await wait(() => !card(), "External removal left an installed plugin card");
  await fixture("reinstall");
  await wait(card, "The fresh installation did not appear");
  await wait(async () => {
    const fresh = (await request({ operation: "list" })).plugins.find(
      (plugin) => plugin.id === "native-counter",
    );
    return fresh?.incarnation && fresh.incarnation !== original.incarnation;
  }, "Reinstallation reused the removed plugin identity");
  const settings = await wait(() => {
    const action = card()?.querySelector(".plugin-row-links .plugin-text");
    return action && !action.disabled ? action : null;
  }, "The fresh plugin settings action is unavailable");
  settings.click();
  await wait(
    () => document.querySelector('[data-native-plugin="settings"]'),
    "The fresh plugin settings did not open",
  );
  await wait(async () => {
    try {
      return await window.nativePluginOpen("native-counter:counter");
    } catch (error) {
      if (String(error).includes("layoutHost.viewUnavailable")) return false;
      throw error;
    }
  }, "The fresh plugin view was not registered");
  await wait(
    () => counter()?.querySelector("output").textContent === "0",
    "The fresh installation inherited the old counter state",
  );
  management().click();
  await wait(card, "Plugin management did not show the fresh installation");
  const more = card().querySelector('[data-action="more"]');
  more.click();
  const uninstall = await wait(() => {
    const menuId = more.getAttribute("aria-controls");
    const menu = menuId && document.getElementById(menuId);
    return menu?.querySelector('[role="menuitem"]');
  }, "The plugin menu did not open");
  uninstall.click();
  const confirm = () =>
    document.querySelector(
      ".plugin-uninstall-dialog[open] .situate-button--danger",
    );
  await wait(confirm, "The uninstall confirmation did not open");
  if (confirm().disabled)
    throw new Error("The idle plugin could not be uninstalled");
  confirm().click();
  await wait(
    () => !card() && !document.querySelector(".plugin-uninstall-dialog[open]"),
    "Uninstall did not remove the installed plugin card",
  );
  await fixture("assertAbsent");
  await window.nativeScheduleSmoke(current.id).checkRuns();
  await invoke("smoke_progress", { stage: "plugin-runtime-interacted" });
};
