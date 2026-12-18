(() => {
  const profile = window.syncSmokeAging;
  const { invoke, wait } = window.nativeSmokeWait;
  const now = () => performance.now();
  const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
  const initial = "# Garden\n";
  const burst = "spring days\n";
  profile.expected = initial + burst.repeat(6);

  const stats = (samples) => {
    if (!samples.length) throw new Error("Missing timing samples");
    const sorted = [...samples].sort((a, b) => a - b);
    const at = (p) => Math.round(sorted[Math.ceil(sorted.length * p) - 1]);
    return {
      count: samples.length,
      median: at(0.5),
      p95: at(0.95),
      max: at(1),
      atLeast100: samples.filter((ms) => ms >= 100).length,
    };
  };

  profile.verify = async (scope, readText) => {
    const reply = await invoke("files_request", {
      request: {
        workspaceId: scope,
        operation: "revision",
        path: "Daily.md",
        exactPath: true,
        revision: profile.sample,
      },
    });
    const aged = profile.name === "five-years";
    if (
      reply.status !== "ok" ||
      reply.document.version.text !== (aged ? "Garden log 91250\n" : initial)
    )
      throw new Error(
        "Restored history did not contain the expected middle revision",
      );
    if (
      aged &&
      !(await readText(scope, "Archive-059/day-20.md")).startsWith(
        "Garden log 059/20: sample 000,",
      )
    )
      throw new Error("Restored archive did not match");
  };

  profile.measureChat = async ({
    owner,
    scope,
    sync,
    quiet,
    channel,
    fixture,
    mark,
    verifyChat,
    verifyTurn,
  }) => {
    const sample = await invoke("ai_conversation_history", {
      scope,
      conversation: "journal-059-1",
      limit: 1,
    });
    if (
      sample.metadata.selectedEntryId !== "m39" ||
      sample.entries[0].data.message.content !==
        "Observation journal-059-1/39: " +
          "Review the garden notes for this week. ".repeat(320)
    )
      throw new Error("Missing archived chat history");

    const check = await sync("syncNow");
    if (!Number.isSafeInteger(check.checkId))
      throw new Error("Missing chat warm-up check ticket");
    let before = await quiet(sync, (s) => s.checkId === check.checkId);
    if (owner) await channel.publish("chatReady");
    else await channel.take("chatReady");

    for (const [step, action, verify] of [
      ["chat", "saveFirstMixedChat", verifyChat],
      ["turn", "continueMixedChat", verifyTurn],
    ]) {
      let start;
      if (owner) {
        start = Number(await channel.take(`${step}Sent`));
      } else {
        start = Date.now();
        await fixture(action, scope);
      }
      await sync("syncNow");
      before = await quiet(
        sync,
        (s) => s.lastIntegratedAt > before.lastIntegratedAt,
      );
      if (owner) {
        await verify();
        const ms = Date.now() - start;
        if (!(ms > 0)) throw new Error("Invalid chat exchange time");
        await mark(`aging-${step}-peer-read-ms-${ms}`);
        await channel.publish(`${step}Read`);
      } else {
        await channel.publish(`${step}Sent`, String(start));
        await channel.take(`${step}Read`);
      }
    }
  };

  profile.measure = async ({ scope, click, sync, quiet, readText, mark }) => {
    await invoke("smoke_window_state", { focus: true });
    const polls = [];
    let before = await quiet(sync);
    for (let i = 0; i < 3; i++) {
      const start = now();
      const check = await sync("syncNow");
      if (!Number.isSafeInteger(check.checkId))
        throw new Error("Missing check ticket");
      const next = await quiet(sync, (s) => s.checkId === check.checkId);
      if (
        next.bindingId !== before.bindingId ||
        next.lastIntegratedAt !== before.lastIntegratedAt
      )
        throw new Error("The no-change check integrated a different revision");
      polls.push(Math.round(now() - start));
      before = next;
    }
    await mark(`aging-polls-${JSON.stringify(polls)}`);
    const start = now();
    const frames = [],
      gaps = [],
      handlers = [],
      saves = [],
      reads = [];
    let previousFrame = start,
      previousTimer = start,
      frame;
    const timer = setInterval(() => {
      const t = now();
      gaps.push(t - previousTimer);
      previousTimer = t;
    }, 16);
    const tick = () => {
      const t = now();
      frames.push(t - previousFrame);
      previousFrame = t;
      frame = requestAnimationFrame(tick);
    };
    frame = requestAnimationFrame(tick);
    try {
      const nav = document.querySelector(
        'button[aria-label="Open navigation"]',
      );
      if (nav?.getBoundingClientRect().width) nav.click();
      await click("Files");
      const row = await wait(
        () =>
          document.querySelector(
            'button.file-entry[aria-description="Daily.md"]',
          ),
        "Daily.md not listed",
        { interval: 10, timeout: 60000 },
      );
      const tree = now();
      row.click();
      await click("Edit source");
      const field = await wait(
        () => document.querySelector("textarea.source-text:not([readonly])"),
        "Daily.md not editable",
        { interval: 10, timeout: 60000 },
      );
      const opened = now();
      if (field.value !== initial) throw new Error("Unexpected initial note");
      let text = initial;
      for (let i = 0; i < 6; i++) {
        for (const c of burst) {
          await sleep(70);
          text += c;
          const t = now();
          field.value = text;
          field.dispatchEvent(new Event("input", { bubbles: true }));
          handlers.push(now() - t);
        }
        const lastInput = now();
        await wait(
          async () => {
            const t = now();
            const value = await readText(scope, "Daily.md");
            reads.push(now() - t);
            return value === text;
          },
          "Daily.md did not autosave",
          { interval: 80, timeout: 60000 },
        );
        saves.push(Math.round(now() - lastInput));
      }
      const saved = now();
      await mark(
        `aging-interaction-${JSON.stringify({
          tree: Math.round(tree - start),
          open: Math.round(opened - tree),
          handlers: stats(handlers),
          saves,
          reads: stats(reads),
        })}`,
      );
      await quiet(sync, (s) => s.lastIntegratedAt > before.lastIntegratedAt);
      await mark(
        `aging-settled-${JSON.stringify({
          tail: Math.round(now() - saved),
          frames: stats(frames),
          timers: stats(gaps),
          visible: document.visibilityState,
        })}`,
      );
    } finally {
      clearInterval(timer);
      cancelAnimationFrame(frame);
    }
  };
})();
