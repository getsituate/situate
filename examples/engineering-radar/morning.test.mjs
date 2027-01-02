import assert from "node:assert/strict";
import { readFile, readdir } from "node:fs/promises";
import test from "node:test";
import defineService from "./workspace/.situate/plugins/engineering-radar/code/service.js";

const plugin = new URL(
  "./workspace/.situate/plugins/engineering-radar/",
  import.meta.url,
);
const dayPath = "Radar/Day.json";
const boardPath = "Radar/Board.json";
const adrPath = "Handbook/ADR-017 - Sign-in migration.md";

async function example() {
  const records = new Map();
  for (const dir of ["Notes", "Handbook", "Radar"]) {
    const folder = new URL(`./workspace/${dir}/`, import.meta.url);
    for (const name of await readdir(folder)) {
      records.set(
        `${dir}/${name}`,
        await readFile(new URL(name, folder), "utf8"),
      );
    }
  }
  const revisions = new Map();
  function read(path) {
    const text = records.get(path);
    if (text === undefined) throw new Error(`Missing ${path}`);
    if (!revisions.has(text)) revisions.set(text, `r${revisions.size}`);
    return { text, revision: revisions.get(text) };
  }
  const files = {
    read,
    list({ roots, extensions }) {
      return [...records.keys()]
        .filter(
          (path) =>
            roots.some((root) => path.startsWith(`${root}/`)) &&
            extensions.some((ext) => path.endsWith(ext)),
        )
        .map((path) => ({ path }));
    },
    readMany(paths) {
      return paths.map((path) => ({ path, ...read(path) }));
    },
    write(path, text, expected) {
      assert.ok(path === dayPath || path === boardPath);
      if (expected !== read(path).revision)
        return { isError: true, outcome: "conflict" };
      records.set(path, text);
      return { change: { after: text, afterRevision: read(path).revision } };
    },
  };
  const manifest = JSON.parse(
    await readFile(new URL("code/plugin.json", plugin), "utf8"),
  );
  const providers = new Map();
  for (const id of manifest.dependencies) {
    const folder = new URL(`../${id}/`, plugin);
    const info = JSON.parse(
      await readFile(new URL("code/plugin.json", folder), "utf8"),
    );
    assert.equal(info.id, id);
    if (info.kind === "connection") {
      records.set(
        `${id}/records.json`,
        await readFile(new URL("data/records.json", folder), "utf8"),
      );
    }
    const { default: define } = await import(
      new URL(`code/${info.serviceEntry}`, folder)
    );
    const service = await define({ pluginId: id, scheduling: true });
    assert.deepEqual(
      Object.keys(service.exports).sort(),
      [...info.exports].sort(),
    );
    providers.set(id, { info, service });
  }
  const calls = [];
  const dependencies = {
    async invoke(id, operation, args) {
      calls.push([id, operation]);
      const { info, service } = providers.get(id);
      assert.ok(info.exports.includes(operation));
      const host =
        info.kind === "connection"
          ? { data: { read: (path) => read(`${id}/${path}`) } }
          : { files: { list: files.list, readMany: files.readMany } };
      const result = await service.exports[operation](structuredClone(args), {
        ...host,
        signal: new AbortController().signal,
      });
      return structuredClone(result);
    },
  };
  const context = {
    dependencies,
    files: {
      list(query) {
        assert.deepEqual(query.roots, ["Notes"]);
        return files.list(query);
      },
      read: (path) => {
        assert.equal(path, boardPath);
        return files.read(path);
      },
      readMany(paths) {
        assert.ok(
          paths.every((path) => path === dayPath || path.startsWith("Notes/")),
        );
        return files.readMany(paths);
      },
      write: (...args) => files.write(...args),
    },
  };
  async function invoke(action, args = {}) {
    const service = await defineService({});
    return service.exports[action](args, context);
  }
  return {
    records,
    files,
    providers,
    calls,
    dependencies,
    open: () => invoke("prepareMorning"),
    save: (revision, patch) => invoke("saveDay", { revision, patch }),
    check: (boardRevision) => invoke("checkBoard", { boardRevision }),
    async refresh() {
      const service = await defineService({ scheduling: true });
      const { action } = service.schedules[0];
      return service.exports[action.name](action.args, context);
    },
  };
}

const daily = (model) =>
  model.meetings.find((meeting) => meeting.id === "daily").sections;

test("the planner and its required plugins support both desktop platforms", async () => {
  const manifest = async (id) =>
    JSON.parse(
      await readFile(new URL(`../${id}/code/plugin.json`, plugin), "utf8"),
    );
  const radar = await manifest("engineering-radar");
  assert.deepEqual(radar.platforms, ["macos", "windows"]);
  for (const id of radar.dependencies) {
    const dependency = await manifest(id);
    for (const platform of radar.platforms) {
      assert.ok(
        dependency.platforms.includes(platform),
        `${id} on ${platform}`,
      );
    }
  }
});

test("the weekday refresh ships paused, without a device or run history", async () => {
  const json = async (path) =>
    JSON.parse(await readFile(new URL(path, plugin), "utf8"));
  const manifest = await json("code/plugin.json");
  const service = await defineService({ scheduling: true });
  assert.deepEqual(manifest.exports, Object.keys(service.exports));
  for (const flags of [{}, { scheduling: false }]) {
    const legacy = await defineService(flags);
    assert.ok(!("schedules" in legacy));
    assert.deepEqual(Object.keys(legacy.exports), manifest.exports);
  }

  const [definition] = service.schedules;
  assert.equal(service.schedules.length, 1);
  assert.equal(definition.title, "Refresh Engineering Radar");
  assert.equal(definition.catchUp, "latest");
  assert.deepEqual(definition.rule, {
    kind: "weekly",
    time: "08:30",
    weekdays: [1, 2, 3, 4, 5],
  });
  assert.deepEqual(definition.action, {
    kind: "export",
    name: "refreshBoard",
    args: {},
  });
  const runtime = new URL(".runtime/", plugin);
  assert.deepEqual((await readdir(runtime)).sort(), [
    "identity",
    "schedules.json",
  ]);
  // A portable schedule must belong to a plugin instance, not a device.
  assert.match(
    await readFile(new URL("identity", runtime), "utf8"),
    /^[\da-f]{8}-(?:[\da-f]{4}-){3}[\da-f]{12}$/,
  );
  const seed = await json(".runtime/schedules.json");
  const { epoch } = seed.data[definition.id];
  assert.match(epoch, /^[0-9a-f]{8}-(?:[0-9a-f]{4}-){3}[0-9a-f]{12}$/);
  assert.deepEqual(seed, {
    version: 1,
    data: {
      [definition.id]: {
        definition,
        // Choosing a device for an imported schedule does not bind its time zone.
        rule: { ...definition.rule, timeZone: "Europe/Berlin" },
        paused: true,
        selected: {},
        epoch,
      },
    },
  });
});

test("scheduled work updates the plan and briefs without sending or changing saved edits", async (t) => {
  const { open, save, refresh, records, files } = await example();
  const board = () => JSON.parse(records.get(boardPath)).board;
  const initial = await open();
  const saved = await save(initial.revision, {
    notes: { daily: "Ask about the test account" },
    decisions: {
      migration: { status: "draft", text: "Check the retry key." },
      telemetry: { status: "dismissed" },
    },
  });
  assert.equal(saved.boardRevision, initial.boardRevision);
  assert.deepEqual(saved, await open());
  assert.deepEqual(JSON.parse(records.get(boardPath)), {
    version: 1,
    board: null,
  });

  const before = new Map(records);
  const write = t.mock.method(files, "write");
  await refresh();
  assert.equal(write.mock.callCount(), 1);
  assert.equal(write.mock.calls[0].arguments[0], boardPath);
  const first = board();
  assert.equal(first.blocks[0].id, "migration");
  assert.ok(
    ![...first.blocks, ...first.deferred].some((row) => row.id === "telemetry"),
  );
  assert.deepEqual(
    first.blocks.find((b) => b.id === "daily").sections,
    daily(saved.model),
  );
  assert.doesNotMatch(
    records.get(boardPath),
    /test account|Check the retry key/,
  );
  before.set(boardPath, records.get(boardPath));
  assert.deepEqual(records, before);

  records.set(
    adrPath,
    records.get(adrPath).replace("September 30", "November 1"),
  );
  await refresh();
  const agreement = (board) =>
    board.blocks.find((b) => b.id === "architecture").sections[0].lines[0];
  assert.match(agreement(first), /September 30/);
  assert.match(agreement(board()), /November 1/);
  assert.deepEqual((await open()).model.state, saved.model.state);
});

test("polling reads only the board until it changes, then uses live sources and day state", async (t) => {
  const { open, save, check, refresh, records, files } = await example();
  const initial = await open();
  const read = t.mock.method(files, "read");
  const list = t.mock.method(files, "list");
  const batch = t.mock.method(files, "readMany");
  assert.deepEqual(await check(initial.boardRevision), { unchanged: true });
  assert.deepEqual(
    read.mock.calls.map((call) => call.arguments),
    [[boardPath]],
  );
  assert.equal(list.mock.callCount(), 0);
  assert.equal(batch.mock.callCount(), 0);

  const { boardRevision } = await refresh();
  assert.notEqual(boardRevision, initial.boardRevision);
  const saved = await save(initial.revision, { access: true });
  assert.equal(saved.boardRevision, boardRevision);
  records.delete(adrPath);
  const current = await check(initial.boardRevision);
  assert.deepEqual(current, await open());
  assert.equal(current.revision, saved.revision);
  assert.equal(current.boardRevision, boardRevision);
  assert.deepEqual(current.model.alerts, []);
  assert.doesNotMatch(
    current.model.items.find((i) => i.id === "mobile").draft,
    /September/,
  );
});

test("a concurrent board write wins and the scheduled action fails without retrying", async (t) => {
  const { files, records, refresh } = await example();
  const newer = JSON.stringify({ version: 1, board: { day: "Wednesday" } });
  const readMany = files.readMany;
  files.readMany = (paths) => {
    records.set(boardPath, newer);
    return readMany(paths);
  };
  const write = t.mock.method(files, "write");
  await assert.rejects(refresh, /confirm the board refresh/);
  assert.equal(write.mock.callCount(), 1);
  assert.equal(records.get(boardPath), newer);
});

test("a source edit during preparation leaves the last board intact", async (t) => {
  const { files, records, refresh } = await example();
  await refresh();
  const previous = records.get(boardPath);
  const readMany = files.readMany;
  files.readMany = (paths) => {
    const rows = readMany(paths);
    const path = "Notes/Architecture sync.md";
    records.set(path, records.get(path).replace("two more", "three more"));
    return rows;
  };
  const write = t.mock.method(files, "write");
  await assert.rejects(refresh, /records changed/);
  assert.equal(write.mock.callCount(), 0);
  assert.equal(records.get(boardPath), previous);
});

test("invalid records or a newer board format prevent the scheduled write", async (t) => {
  for (const [path, text] of [
    [dayPath, "{"],
    ["jira/records.json", "{"],
    [boardPath, '{"version":2,"board":null}'],
  ]) {
    const { files, records, refresh } = await example();
    records.set(path, text);
    const write = t.mock.method(files, "write");
    await assert.rejects(refresh);
    assert.equal(write.mock.callCount(), 0);
  }
});

test("a save warning is reported without repeating the write", async (t) => {
  const { files, records, refresh } = await example();
  const save = files.write;
  const write = t.mock.method(files, "write", (...args) => ({
    ...save(...args),
    isError: true,
    warning: "history",
  }));
  await assert.rejects(refresh, /Board saved/);
  assert.equal(write.mock.callCount(), 1);
  assert.ok(JSON.parse(records.get(boardPath)).board);
});

test("Radar uses every declared connection and reads the migration decision through the source", async () => {
  const { open, providers, calls } = await example();
  const { model } = await open();
  assert.deepEqual(
    [...providers.values()].map(({ info }) => [info.kind, info.name]).sort(),
    [
      ["connection", "GitHub"],
      ["connection", "Jira"],
      ["connection", "Slack"],
      ["connection", "Work Calendar"],
      ["connection", "Work Email"],
      ["source", "Engineering Handbook"],
    ],
  );
  assert.deepEqual(new Set(calls.map(([id]) => id)), new Set(providers.keys()));
  const review = model.items.find(({ id }) => id === "login");
  assert.match(review.draft, /through September 30/);
  assert.match(review.draft, /two more releases/);
  assert.ok(
    review.evidence.some(
      (item) =>
        item.label.includes("Engineering Handbook") &&
        item.text.includes("September 30"),
    ),
  );
  assert.ok(
    review.evidence.some(
      (item) =>
        item.label.includes("Notes") && item.text.includes("two more releases"),
    ),
  );
  assert.ok(
    review.evidence.some(
      (item) =>
        item.label.includes("Slack") && item.text.includes("release checklist"),
    ),
  );
  assert.ok(review.evidence.some((item) => item.label.includes("AUTH-87")));
});

test("personal rollout notes and the handbook change the two suggestions independently", async () => {
  const { open, records } = await example();
  const suggestions = async () =>
    (await open()).model.items
      .filter(({ id }) => ["mobile", "login"].includes(id))
      .map(({ draft }) => draft);
  const note = "Notes/Architecture sync.md";
  records.set(note, records.get(note).replace("two more", "three more"));
  const before = await suggestions();
  assert.equal(before.length, 2);
  for (const text of before) {
    assert.match(text, /September 30/);
    assert.match(text, /three more releases/);
  }
  records.delete(note);
  records.set(
    adrPath,
    records.get(adrPath).replace("September 30", "November 1"),
  );
  for (const text of await suggestions()) {
    assert.match(text, /November 1/);
    assert.doesNotMatch(text, /September|more releases/);
  }
  records.delete(adrPath);
  for (const text of await suggestions()) {
    assert.match(text, /confirm the cutoff/);
    assert.doesNotMatch(text, /November|September/);
  }
});

test("the two drafts use just the rollout estimate, not other meeting notes", async () => {
  const { open, records } = await example();
  const note = "Notes/Architecture sync.md";
  const followUp = "Ask Jordan about the staffing plan.";
  const estimate = "Mobile needs one more release to switch over.";
  for (const [text, include] of [
    [followUp, false],
    [`${followUp}\n\n${estimate} ${followUp}`, true],
    [`${estimate}\nMobile needs three more releases to switch over.`, false],
  ]) {
    records.set(note, text);
    const { model } = await open();
    for (const id of ["login", "mobile"]) {
      const item = model.items.find((item) => item.id === id);
      assert.doesNotMatch(JSON.stringify(item), /staffing|three more releases/);
      assert.equal(item.draft.includes(estimate), include);
      assert.match(item.draft, /September 30/);
    }
  }
});

test("reinstating the v1 route withdraws the suggested objection, not Alex’s edit", async () => {
  const { open, save, records } = await example();
  const { revision } = await open();
  const draft = {
    status: "draft",
    text: "Have we checked v1 traffic by app version?",
  };
  await save(revision, { decisions: { login: draft } });
  const path = "github/records.json";
  const pulls = JSON.parse(records.get(path));
  const login = pulls.find(({ id }) => id === "login");
  login.diff = login.diff.replace("- router.post", "  router.post");
  records.set(path, JSON.stringify(pulls));
  const { model } = await open();
  assert.equal(model.items.find(({ id }) => id === "login").draft, "");
  assert.deepEqual(model.state.decisions.login, draft);
  assert.match(
    model.items.find(({ id }) => id === "mobile").draft,
    /September 30/,
  );
});

test("only an unambiguous date in the decision counts as a commitment", async () => {
  const { open, records } = await example();
  const original = records.get(adrPath);
  for (const change of [
    original.replace("September 30", "February 31"),
    original.replace("## Decision", "## Superseded"),
    original.replace(
      "September 30.",
      "September 30.\n\nThe mobile team hasn’t agreed yet.",
    ),
  ]) {
    records.set(adrPath, change);
    const { model } = await open();
    for (const id of ["login", "mobile"]) {
      const item = model.items.find((item) => item.id === id);
      assert.match(item.draft, /confirm the cutoff/);
      assert.doesNotMatch(item.draft, /September|February/);
    }
  }
  records.set(adrPath, original.replaceAll("\n", "\r\n"));
  records.delete("Handbook/Release checklist.md");
  assert.match(
    (await open()).model.items.find((item) => item.id === "login").draft,
    /September 30/,
  );
});

test("a stale handbook response or failed connection cannot replace the last briefing", async () => {
  const { dependencies, refresh, records } = await example();
  await refresh();
  const before = new Map(records);
  const call = dependencies.invoke;
  dependencies.invoke = async (...args) => {
    const result = await call(...args);
    if (args[1] === "documentSourceContent")
      result.provenance.ref.revision = "other";
    return result;
  };
  await assert.rejects(refresh, /verify/);
  dependencies.invoke = (id, ...args) => {
    if (id === "slack") throw new Error("Offline");
    return call(id, ...args);
  };
  await assert.rejects(refresh, /Offline/);
  assert.deepEqual(records, before);
});

test("a connection change during preparation leaves the previous board intact", async () => {
  const { refresh, dependencies, records } = await example();
  const previous = records.get(boardPath);
  const call = dependencies.invoke;
  dependencies.invoke = async (...args) => {
    const result = await call(...args);
    if (args[0] === "github") {
      const key = "github/records.json";
      records.set(
        key,
        records.get(key).replace("payments API", "payments service"),
      );
    }
    return result;
  };
  await assert.rejects(refresh, /records changed/);
  assert.equal(records.get(boardPath), previous);
});

test("a changed or missing decision changes the suggested reply, not the saved draft", async () => {
  const { open, save, records } = await example();
  const reply = async () =>
    (await open()).model.items.find((item) => item.id === "mobile");
  const path = adrPath;
  assert.match((await reply()).draft, /September 30/);
  records.set(path, records.get(path).replace("September 30", "November 1"));
  assert.match((await reply()).draft, /November 1/);
  const draft = { status: "draft", text: "Let’s agree on a date today." };
  await save((await open()).revision, { decisions: { mobile: draft } });
  records.delete(path);
  assert.doesNotMatch((await reply()).draft, /November|September/);
  assert.deepEqual((await open()).model.state.decisions.mobile, draft);
});

test("show commitments in the relevant drafts and leave only the staging conflict on Today", async () => {
  const { open } = await example();
  const { model } = await open();
  assert.deepEqual(
    model.alerts.map((item) => item.id),
    ["staging"],
  );
  const refinement = model.meetings.find(
    (meeting) => meeting.id === "refinement",
  );
  assert.doesNotMatch(JSON.stringify(refinement.sections), /PAY-/);
  assert.match(JSON.stringify(refinement.evidence), /PAY-142/);
  const email = model.items.find((item) => item.kind === "email");
  assert.match(email.draft, /by Thursday afternoon/);
  const review = model.items.find((item) => item.id === "login");
  assert.match(review.draft, /September 30/);
  assert.match(review.draft, /older clients/);
});

test("the staging slot and Lisa's promise survive independent edits and reordering", async () => {
  const { open, records } = await example();
  const path = "Notes/Checkout launch.md";
  const [, promise, slot] = records
    .get(path)
    .trim()
    .split(/\r?\n\s*\r?\n/);
  const privateNote = "Internal only: check with Nora first.";
  for (const [notes, hasPromise, conflict] of [
    [slot, false, true],
    [promise, true, false],
    [`${slot}\n\n${promise} ${privateNote}`, true, true],
    [
      `${promise}\n\n${promise.replace("Thursday", "Friday")}\n\n${slot}`,
      false,
      true,
    ],
    [`${slot.replace("10:00", "15:30")}\n\n${promise}`, true, false],
  ]) {
    records.set(path, notes);
    const { model } = await open();
    const mail = model.items.find((item) => item.kind === "email");
    assert.equal(mail.draft.includes("Thursday afternoon"), hasPromise);
    if (!hasPromise) assert.match(mail.draft, /check the delivery date/);
    assert.doesNotMatch(
      JSON.stringify([mail.draft, mail.evidence]),
      /staging|Nora|Internal only/,
    );
    assert.equal(
      model.alerts.some(({ id }) => id === "staging"),
      conflict,
    );
    assert.equal(
      daily(model).at(-1).lines[0].includes("maintenance"),
      conflict,
    );
    assert.equal(model.state.access, false);
  }
});

test("standup and today reflect the same staging change and time budget after reopening", async () => {
  const { open, save } = await example();
  const { model, revision } = await open();
  assert.equal(model.meetings.length, 4);
  assert.equal(model.items.length, 5);
  assert.equal(model.alerts[0].id, "staging");
  assert.match(daily(model).at(-1).lines[0], /maintenance/);
  assert.match(daily(model)[1].lines.join(), /test retries on staging/);
  assert.doesNotMatch(daily(model)[1].lines.join(), /PAY-|#482/);
  await save(revision, {
    access: true,
    minFocus: 120,
    notes: { daily: "Check with Mina" },
  });
  assert.deepEqual(await save(revision, { notes: {} }), { conflict: true });
  const updated = (await open()).model;
  assert.equal(updated.state.notes.daily, "Check with Mina");
  assert.equal(
    updated.alerts.some((alert) => alert.id === "staging"),
    false,
  );
  assert.match(daily(updated).at(-1).lines[0], /confirmed/);
  assert.doesNotMatch(
    daily(updated)[1].lines.join(),
    /test retries on staging/,
  );
});

test("a staging confirmation in Slack clears the blocker on the next scheduled refresh", async () => {
  const { open, records, refresh, check } = await example();
  const { boardRevision, model } = await open();
  assert.equal(model.alerts.length, 1);
  const path = "slack/records.json";
  const slack = JSON.parse(records.get(path));
  slack.access = {
    from: "Nora Reed",
    channel: "#platform",
    granted: false,
    text: "No access yet.",
  };
  records.set(path, JSON.stringify(slack));
  await refresh();
  const pending = await check(boardRevision);
  assert.equal(pending.model.alerts.length, 1);
  slack.access = {
    granted: true,
    from: "Nora Reed",
    channel: "#platform · 08:44",
    text: "Staging is ready for you this afternoon.",
  };
  records.set(path, JSON.stringify(slack));
  await refresh();
  const next = await check(boardRevision);
  assert.deepEqual(next.model.alerts, []);
  assert.equal(next.model.accessFromSlack, true);
  assert.match(daily(next.model)[2].lines[0], /Nora confirmed/);
  assert.equal(next.model.state.access, false);
  assert.ok(
    next.model.meetings
      .find((m) => m.id === "daily")
      .evidence.some((row) => row.text === slack.access.text),
  );
});

test("moving maintenance past the fallback removes the conflict without claiming access", async () => {
  const { open, records } = await example();
  const path = "slack/records.json";
  const slack = JSON.parse(records.get(path));
  slack.maintenance.start = "11:00";
  records.set(path, JSON.stringify(slack));
  const { model } = await open();
  assert.equal(
    model.alerts.some((alert) => alert.id === "staging"),
    false,
  );
  assert.match(daily(model).at(-1).lines[0], /confirm staging access/);
});
