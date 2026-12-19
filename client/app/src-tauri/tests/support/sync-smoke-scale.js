(() => {
  const profile = window.syncSmokeAging;
  const { invoke, wait } = window.nativeSmokeWait;
  const rounds = "ABCDEFGHIJKLMNOPQRST";
  const last = rounds.at(-1);
  const clock = () =>
    Math.round((performance.timeOrigin + performance.now()) * 1000);
  const elapsed = (start) => Math.round((performance.now() - start) * 1000);
  const frame = () =>
    new Promise((resolve) => {
      requestAnimationFrame(resolve);
    });
  const check = (ok) => {
    if (!ok) throw new Error("Load fixture mismatch");
  };
  const history = (scope, n) =>
    invoke("ai_conversation_history", {
      scope,
      conversation: `archive-${n}`,
      limit: 20,
    });

  profile.verify = async (scope, readText) => {
    const revision = await invoke("files_request", {
      request: {
        workspaceId: scope,
        operation: "revision",
        path: "Daily.md",
        exactPath: true,
        revision: profile.sample,
      },
    });
    const middle = profile.name === "extreme" ? 249999 : 199;
    check(revision.document.version.text === `Garden log ${middle}\n`);
    const file = profile.chats * 2 - 1;
    const directory = String(Math.floor(file / 100)).padStart(4, "0");
    const note = await readText(scope, `Beds-${directory}/bed-${file}.md`);
    check(
      note.length === 500000 && note.startsWith(String(file).padStart(6, "0")),
    );
    const n = profile.chats - 2;
    const page = await history(scope, n);
    const [text, image] = page.entries.at(-1).data.message.content;
    check(
      text.text === `Observation archive-${n}/19` &&
        image.data.startsWith("attachment:"),
    );
    const { reference, bytes } = await invoke("ai_attachment_read", {
      scope,
      id: image.data.slice(11),
    });
    check(
      reference.name === `bed-${n}.gif` && bytes[13] * 256 + bytes[14] === n,
    );
  };

  const editor = async (click) => {
    await invoke("smoke_window_state", { focus: true });
    const nav = document.querySelector('button[aria-label="Open navigation"]');
    if (nav?.getBoundingClientRect().width) nav.click();
    await click("Files");
    (
      await wait(
        () =>
          document.querySelector(
            'button.file-entry[aria-description="Daily.md"]',
          ),
        "Daily.md not listed",
      )
    ).click();
    await click("Edit source");
    return wait(
      () => document.querySelector("textarea.source-text:not([readonly])"),
      "Editor not ready",
    );
  };

  const interact = async (field, scope, i, sync, quiet, readText) => {
    const before = await quiet(sync);
    const polling = sync("syncNow");
    const text = "# Garden\n" + rounds.slice(0, i + 1);
    field.focus();
    const start = performance.now();
    field.setRangeText(
      rounds[i],
      field.value.length,
      field.value.length,
      "end",
    );
    field.dispatchEvent(new Event("input", { bubbles: true }));
    const listStart = performance.now();
    const listing = invoke("ai_conversations", { scope, archived: false }).then(
      (rows) => {
        check(rows.length > 0 && rows.every((row) => row.id));
        return elapsed(listStart);
      },
    );
    const n =
      1 + 2 * Math.floor((i * (profile.chats / 2 - 1)) / (rounds.length - 1));
    const openStart = performance.now();
    const opening = invoke("ai_conversation_snapshot", {
      scope,
      conversation: `archive-${n}`,
    }).then(({ record }) => {
      check(
        record.id === `archive-${n}` &&
          record.messages.at(-1).content === `Observation archive-${n}/19`,
      );
      return elapsed(openStart);
    });
    const input = (async () => {
      await frame();
      await frame();
      check(
        document.visibilityState === "visible" &&
          document.activeElement === field &&
          field.getClientRects().length &&
          field.value === text,
      );
      return elapsed(start);
    })();
    const [ticket, list, open, visible] = await Promise.all([
      polling,
      listing,
      opening,
      input,
    ]);
    check(Number.isSafeInteger(ticket.checkId));
    await wait(
      async () => (await readText(scope, "Daily.md")) === text,
      "Editor did not save",
      { timeout: 60000 },
    );
    // The overlapping poll may have captured only the editor draft.
    const saved = await sync("syncNow");
    await quiet(
      sync,
      (s) =>
        s.checkId === saved.checkId &&
        s.lastIntegratedAt > before.lastIntegratedAt,
    );
    return [visible, list, open];
  };

  profile.measureScale = async ({
    owner,
    scope,
    click,
    sync,
    quiet,
    readText,
    channel,
    fixture,
    mark,
  }) => {
    await mark("aging-load-start");
    const field = owner ? null : await editor(click);
    for (const [i, key] of [...rounds].entries()) {
      const id = `season-${i}`;
      const draft = `Check bed ${i}.`;
      await mark(`aging-load-${key}`);
      if (owner) {
        await channel.take("editReady" + key, 240000);
        await mark(`aging-fetch-edit-${key}`);
        const edit = await sync("syncNow");
        await quiet(sync, (s) => s.checkId === edit.checkId);
        await mark(`aging-read-edit-${key}`);
        await wait(
          async () =>
            (await readText(scope, "Daily.md")) ===
            "# Garden\n" + rounds.slice(0, i + 1),
          "Saved note did not reach the other workspace",
          { timeout: 240000, interval: 500 },
        );
        await channel.publish("editSeen" + key);
        await mark(`aging-await-chat-${key}`);
        const sent = await channel.take("sent" + key, 240000);
        const ticket = await sync("syncNow");
        check(Number.isSafeInteger(ticket.checkId));
        await quiet(sync, (s) => s.checkId === ticket.checkId);
        const chat = await invoke("ai_conversation_read", {
          scope,
          conversation: id,
        });
        check(chat.id === id && chat.draft === draft);
        await channel.publish(
          "seen" + key,
          String(clock() - Number(sent.split(":")[0])),
        );
      } else {
        const samples = await interact(field, scope, i, sync, quiet, readText);
        await mark(`aging-confirm-edit-${key}`);
        await channel.publish("editReady" + key);
        await channel.take("editSeen" + key, 240000);
        await mark(`aging-create-${key}`);
        const before = await quiet(sync);
        await fixture("timeCapture", "arm");
        const sent = clock();
        const start = performance.now();
        const created = await invoke("ai_create_conversation", {
          scope,
          id,
          title: `Season ${key}`,
          initial: { draft },
        });
        samples.push(elapsed(start));
        check(created.id === id && created.draft === draft);
        await sync("syncNow");
        await quiet(sync, (s) => s.lastIntegratedAt > before.lastIntegratedAt);
        samples.push(await fixture("timeCapture", "read"));
        await channel.publish("sent" + key, [sent, ...samples].join(":"));
        await mark(`aging-confirm-chat-${key}`);
        await channel.take("seen" + key, 240000);
      }
    }
    if (owner) await channel.take("warm" + last, 540000);
    else {
      await mark("aging-finish-edits");
      await quiet(sync);
      await close(scope);
    }
  };

  // The chooser outlives each workspace WebView. Compare monotonic times
  // relative to the shared time origin, not the polled arrival of a reply.
  const close = async (id) => {
    // The workspace WebView can disappear before the close reply arrives.
    // The chooser independently checks that the session has ended.
    const closed = await invoke("workspace_action", {
      action: "close",
      id,
    }).catch(() => undefined);
    // A false reply also means the editor is flushing and will finish
    // closing asynchronously. Only act on a visible sync close prompt.
    if (closed === false) {
      const button = await wait(
        () =>
          [...document.querySelectorAll("dialog[open] button")].find(
            (item) => item.textContent.trim() === "Close now" && !item.disabled,
          ),
        "Workspace did not finish closing",
      );
      button.click();
    }
  };
  profile.reopen = async (channel, mark) => {
    await channel.take("seen" + last, 1400000);
    for (const key of rounds) {
      await mark(`aging-reopen-${key}`);
      const location = await wait(
        async () => {
          const s = await invoke("workspace_snapshot");
          return (
            s.ready && !s.open.length && s.known.length === 1 && s.known[0]
          );
        },
        "Workspace did not close",
        { timeout: 60000 },
      );
      check(location.name === "Paired garden");
      await mark(`aging-opening-${key}`);
      await channel.publish("open" + key);
      const start = clock();
      check(
        await invoke("workspace_action", { action: "open", id: location.id }),
      );
      const ready = Number(await channel.take("ready" + key));
      await channel.publish("warm" + key, String(ready - start));
    }
  };
  profile.ready = async (channel, key, scope, readText, sync, quiet) => {
    check((await readText(scope, "Daily.md")) === "# Garden\n" + rounds);
    await wait(
      () =>
        [
          ...document.querySelectorAll(
            'button[aria-label="Open navigation"],button.workspace-menu',
          ),
        ].some((b) => b.getClientRects().length && !b.disabled),
      "Workspace navigation unavailable",
    );
    await frame();
    await frame();
    await channel.publish("ready" + key, String(clock()));
    await channel.take("warm" + key);
    if (key !== last) {
      await quiet(sync);
      await close(scope);
    }
    return key === last;
  };
})();
