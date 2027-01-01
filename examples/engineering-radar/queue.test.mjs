import assert from "node:assert/strict";
import test from "node:test";
import { queue } from "./workspace/.situate/plugins/engineering-radar/code/queue.js";

// Exercise the component's state and actions without a renderer.
const component = queue({
  vue: {
    defineComponent: (options) => options,
    compile: () => undefined,
    watch: () => {},
    onBeforeUnmount: () => {},
    reactive: (value) => value,
    ref: (value) => ({ value }),
    computed: (get) => Object.defineProperty({}, "value", { get }),
    nextTick: (callback) => Promise.resolve().then(callback),
  },
  ui: {},
});

function inbox() {
  const props = {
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
  return { props, ...component.setup(props) };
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
