import assert from "node:assert/strict";
import test from "node:test";
import { queue } from "./workspace/.situate/plugins/engineering-radar/code/queue.js";
import { dayWriter } from "./workspace/.situate/plugins/engineering-radar/code/ui.js";

// Exercise the component's state and actions without a renderer.
function createQueue(onBeforeUnmount = () => {}) {
  return queue({
    vue: {
      defineComponent: (options) => options,
      compile: () => undefined,
      watch: () => {},
      onBeforeUnmount,
      reactive: (value) => value,
      ref: (value) => ({ value }),
      computed: (get) => Object.defineProperty({}, "value", { get }),
      nextTick: (callback) => Promise.resolve().then(callback),
    },
    ui: {},
  });
}
const component = createQueue();

function inbox(view = component) {
  const props = {
    edits: new Map(),
    model: {
      items: [
        { id: "chat", kind: "slack", priority: 2, draft: "On it." },
        { id: "pr", kind: "review", priority: 1, draft: "Check the index." },
        { id: "mail", kind: "email", priority: 3, draft: "Thanks." },
      ],
      state: { decisions: {} },
    },
    selection: "",
    busy: false,
    go(page, id) {
      assert.equal(page, "queue");
      props.selection = id;
    },
    async save(patch) {
      assert.deepEqual(Object.keys(patch), ["decisions"]);
      props.model.state = patch;
      return true;
    },
  };
  return { props, ...view.setup(props) };
}

test("priority and deep links select the right draft without losing edits", async () => {
  const { props, current, choose, edit, decide } = inbox();
  assert.equal(current.value.id, "pr");
  edit("Check the unique index.");
  choose("chat");
  edit("");
  await decide("sent");
  assert.deepEqual(props.model.state.decisions, {});
  props.selection = "pr";
  assert.equal(current.value.text, "Check the unique index.");
  await decide("draft");
  choose("chat");
  assert.equal(current.value.text, "");
  props.edits = new Map();
  assert.equal(component.setup(props).current.value.text, "On it.");
  props.selection = "pr";
  assert.equal(
    component.setup(props).current.value.text,
    "Check the unique index.",
  );
});

test("Escape refocuses the picker and choosing a message focuses its heading", async () => {
  const {
    current,
    expanded,
    picker,
    heading,
    togglePicker,
    closePicker,
    choose,
  } = inbox();
  const focused = [];
  picker.value = { focus: () => focused.push("picker") };
  heading.value = { focus: () => focused.push(current.value.id) };
  togglePicker();
  assert.equal(expanded.value, true);
  closePicker({ stopPropagation() {} });
  assert.equal(expanded.value, false);
  assert.equal(current.value.id, "pr");
  expanded.value = true;
  choose("chat");
  await Promise.resolve();
  assert.equal(expanded.value, false);
  assert.deepEqual(focused, ["picker", "picker", "chat"]);
});

test("coloring a review preserves signs, indentation, blank lines and literal code", () => {
  const { props, lines, choose } = inbox();
  const diff = [
    '- router.post("/v1/sign-in", legacySignIn)',
    '  router.post("/v2/session", createSession)',
    "",
    "+ const charge = () => client.pay({",
    "+   amount, key: newKey()",
    "+ })",
    "\treturn '<b>charge()</b>'",
  ];
  props.model.items.find((item) => item.id === "pr").diff = diff.join("\r\n");
  assert.deepEqual(
    lines.value.map(({ sign }) => sign),
    ["-", " ", "", "+", "+", "+", ""],
  );
  assert.deepEqual(
    lines.value.map(
      ({ sign, tokens }) => sign + tokens.map(({ text }) => text).join(""),
    ),
    diff,
  );
  assert.deepEqual(
    lines.value.flatMap(({ tokens }) =>
      tokens.filter(({ tone }) => tone).map(({ text }) => text),
    ),
    [
      "post",
      '"/v1/sign-in"',
      "post",
      '"/v2/session"',
      "const",
      "pay",
      "newKey",
      "return",
      "'<b>charge()</b>'",
    ],
  );
  choose("mail");
  assert.deepEqual(lines.value, []);
});

test("editing saves the latest draft automatically without sending", async (t) => {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const { props, edit, current } = inbox();
  const first = Promise.withResolvers();
  let writes = 0;
  props.save = async ({ decisions }) => {
    if (++writes === 1) await first.promise;
    props.model.state.decisions = decisions;
    return true;
  };
  edit("Do we need");
  edit("Do we need a retry?");
  t.mock.timers.tick(450);
  assert.equal(writes, 1);
  edit("Do we need a retry on timeout?");
  first.resolve();
  await new Promise((resolve) => {
    setImmediate(resolve);
  });
  assert.equal(writes, 2);
  assert.equal(current.value.note, "Draft saved");
  assert.deepEqual(props.model.state.decisions.pr, {
    status: "draft",
    text: "Do we need a retry on timeout?",
  });
  assert.equal(component.setup(props).current.value.text, current.value.text);
});

test("closing the queue during autosave drains later edits against the saved revision", async (t) => {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  let close;
  const { props, edit, choose } = inbox(
    createQueue((fn) => {
      close = fn;
    }),
  );
  const first = Promise.withResolvers();
  const snapshot = { value: { revision: "before", model: props.model } };
  const writes = [];
  const writer = dayWriter(
    { value: false },
    async ({ decisions }) => {
      writes.push(decisions);
      if (writes.length === 1) await first.promise;
      snapshot.value = { revision: "saved", model: { state: { decisions } } };
      return true;
    },
    snapshot,
    props.edits,
    assert.fail,
  );
  props.save = writer.run;
  props.finishDrafts = writer.finishDrafts;
  edit("Initial review");
  t.mock.timers.tick(450);
  props.busy = true;
  edit("Revised review");
  choose("mail");
  edit("Latest reply");
  const drained = close();
  assert.equal(writes.length, 1);
  first.resolve();
  await drained;
  t.mock.timers.tick(500);
  assert.equal(writes.length, 2);
  assert.deepEqual(snapshot.value.model.state.decisions, {
    pr: { status: "draft", text: "Revised review" },
    mail: { status: "draft", text: "Latest reply" },
  });
});

test("closing keeps edits available when a save fails or another pane has posted the review", async () => {
  for (const outcome of [
    "first failed",
    "follow-up failed",
    "posted",
    "refresh",
  ]) {
    const first = Promise.withResolvers();
    const snapshot = {
      value: { revision: "before", model: { state: { decisions: {} } } },
    };
    const edits = new Map([["pr", "Latest draft"]]);
    const copies = [];
    let writes = 0;
    const writer = dayWriter(
      { value: false },
      async (patch) => {
        if (patch) writes++;
        await first.promise;
        if (outcome === "first failed" || writes > 1) return false;
        const pr =
          outcome === "posted"
            ? { status: "sent", text: "Posted" }
            : { status: "draft", text: "Other version" };
        snapshot.value = {
          revision: "after",
          model: { state: { decisions: { pr } } },
        };
        return true;
      },
      snapshot,
      edits,
      (id, text) => copies.push([id, text]),
    );
    const saving = writer.run(
      outcome === "refresh" ? undefined : { decisions: {} },
    );
    const closing = writer.finishDrafts(false);
    first.resolve();
    await Promise.all([saving, closing]);
    assert.equal(
      writes,
      outcome === "refresh" ? 0 : outcome === "follow-up failed" ? 2 : 1,
    );
    assert.deepEqual(copies, [["pr", "Latest draft"]]);
    assert.equal(edits.size, 0);
  }
});

test("losing the acknowledgement cannot discard a revert to the old text", async () => {
  const { props } = inbox();
  props.model.state.decisions.pr = { status: "draft", text: "Original" };
  const recovered = [];
  const writer = dayWriter(
    { value: false },
    async () => false,
    { value: { model: props.model } },
    props.edits,
    (id, text) => recovered.push([id, text]),
  );
  const saving = writer.run({
    decisions: { pr: { status: "draft", text: "Revision" } },
  });
  props.edits.set("pr", "Original");
  await Promise.all([saving, writer.finishDrafts(false)]);
  assert.deepEqual(recovered, [["pr", "Original"]]);
});

test("a failed edit remains available on close without another save", async () => {
  const { props } = inbox();
  const recovered = [];
  props.edits.set("mail", "Keep this");
  const writer = dayWriter(
    { value: false },
    assert.fail,
    { value: { model: props.model } },
    props.edits,
    (id, text) => recovered.push([id, text]),
  );
  await writer.finishDrafts(true);
  assert.deepEqual(recovered, [["mail", "Keep this"]]);
});

test("posts, replies and dismissals retain text and other decisions", async () => {
  const { props, current, pending, choose, edit, decide } = inbox();
  assert.equal(current.value.action, "Post comment");
  assert.equal(current.value.label, "Suggested comment");
  await decide("sent");
  assert.equal(current.value.note, "Posted");
  assert.equal(current.value.label, "Comment");
  choose("mail");
  assert.equal(current.value.action, "Send reply");
  edit("Thanks for the logs.");
  await decide("dismissed");
  assert.equal(current.value.done, true);
  await decide("draft");
  assert.equal(current.value.done, false);
  assert.equal(current.value.text, "Thanks for the logs.");
  await decide("sent");
  assert.equal(current.value.note, "Sent");
  assert.deepEqual(props.model.state.decisions, {
    pr: { status: "sent", text: "Check the index." },
    mail: { status: "sent", text: "Thanks for the logs." },
  });
  assert.deepEqual(
    pending.value.map((item) => item.id),
    ["chat"],
  );
  props.selection = "";
  const reopened = component.setup(props);
  assert.equal(reopened.current.value.id, "chat");
  assert.equal(reopened.current.value.action, "Send reply");
  await reopened.decide("sent");
  assert.equal(reopened.current.value.note, "Sent");
  assert.equal(reopened.pending.value.length, 0);
});

test("retrying after a reload never reopens a review posted elsewhere", async () => {
  const { props, current, edit, retry, decide } = inbox();
  const save = props.save;
  props.save = async () => false;
  edit("Local suggestion.");
  await retry();
  const posted = { status: "sent", text: "Posted elsewhere." };
  props.model.state.decisions.pr = posted;
  props.save = save;
  await retry();
  assert.deepEqual(props.model.state.decisions.pr, posted);
  assert.equal(current.value.unsaved, "Local suggestion.");
  assert.equal(current.value.text, posted.text);
  await decide("draft");
  assert.equal(current.value.text, "Local suggestion.");
  assert.equal(current.value.note, "Draft saved");
});

test("a failed save keeps edits and blocks concurrent decisions, not navigation", async () => {
  const { props, current, choose, edit, decide, retry } = inbox();
  const request = Promise.withResolvers();
  let calls = 0;
  props.save = () => {
    calls++;
    return request.promise;
  };
  edit("Keep this suggestion.");
  const saving = decide("sent");
  choose("chat");
  edit("Checking.");
  await decide("dismissed");
  request.resolve(false);
  await saving;
  assert.equal(current.value.text, "Checking.");
  choose("pr");
  assert.equal(current.value.text, "Keep this suggestion.");
  assert.equal(current.value.note, "Unsaved changes");
  assert.equal(current.value.done, false);
  props.busy = true;
  await decide("draft");
  assert.equal(calls, 1);
  props.busy = false;
  props.save = async (patch) => {
    props.model.state = patch;
    return true;
  };
  await retry();
  assert.equal(current.value.note, "Draft saved");
  assert.equal(props.model.state.decisions.chat.text, "Checking.");
});
