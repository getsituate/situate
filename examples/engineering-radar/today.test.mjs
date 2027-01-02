import assert from "node:assert/strict";
import test from "node:test";
import {
  plan,
  today,
} from "./workspace/.situate/plugins/engineering-radar/code/today.js";

function day() {
  return {
    alerts: [],
    meetings: [
      { id: "design", title: "Design", start: "11:30", end: "12:00" },
      { id: "daily", title: "Standup", start: "09:00", end: "09:15" },
      { id: "refinement", title: "Refinement", start: "14:30", end: "15:30" },
      { id: "pair", title: "Pairing", start: "16:00", end: "16:30" },
    ],
    items: [
      { id: "docs", kind: "review", person: "Eli", priority: 4, minutes: 15 },
      {
        id: "question",
        kind: "slack",
        person: "Ben Walsh",
        priority: 2,
        minutes: 10,
      },
      {
        id: "migration",
        kind: "review",
        person: "Sarah Chen",
        priority: 1,
        minutes: 15,
        draft: "Check the index.",
      },
      { id: "api", kind: "review", person: "Mina", priority: 3, minutes: 20 },
      { id: "invite", kind: "email", person: "Lisa", priority: 5, minutes: 5 },
    ],
    tickets: [
      { id: "cleanup", title: "Cleanup", goal: false, minutes: 30 },
      { id: "tests", title: "Tests", goal: true, minutes: 90 },
      { id: "checkout", title: "Checkout", goal: true, minutes: 120 },
    ],
    state: { decisions: {}, minFocus: 90, buffer: 15 },
  };
}

const ids = (rows) => rows.map((row) => row.entry?.id ?? row.type);

test("fits the first review and both goal tickets around meetings and lunch", () => {
  const model = day();
  const before = structuredClone(model);
  const { blocks, totals, reserved, deferred } = plan(model);
  assert.deepEqual(model, before);
  assert.deepEqual(ids(blocks), [
    "migration",
    "daily",
    "checkout",
    "question",
    "open",
    "design",
    "lunch",
    "tests",
    "refinement",
    "api",
    "open",
    "pair",
    "open",
  ]);
  let cursor = 8 * 60 + 45;
  for (const block of blocks) {
    assert.equal(block.start, cursor);
    assert.ok(block.end > block.start);
    if (block.entry?.minutes) {
      assert.equal(block.end - cursor, block.entry.minutes);
    }
    cursor = block.end;
  }
  assert.equal(cursor, 17 * 60);
  assert.deepEqual(totals, {
    focus: 210,
    queue: 45,
    meeting: 135,
    lunch: 60,
    open: 45,
  });
  assert.equal(reserved, 45);
  assert.deepEqual(ids(deferred), ["docs", "invite", "cleanup"]);
});

test("goal tickets can take priority over the first review", () => {
  const model = day();
  model.state.buffer = 30;
  assert.ok(ids(plan(model).deferred).includes("tests"));
  model.state.prioritizeReviews = false;
  const { totals, deferred } = plan(model);
  assert.equal(totals.focus, 210);
  assert.equal(totals.queue, 0);
  assert.ok(ids(deferred).includes("migration"));
  model.state.buffer = 15;
  assert.equal(ids(plan(model).blocks)[0], "migration");
});

test("drafts stay in the plan; sent and dismissed items release time", () => {
  const model = day();
  model.state.decisions.migration = {
    status: "draft",
    text: "Check the index.",
  };
  assert.equal(ids(plan(model).blocks)[0], "migration");
  model.state.decisions.migration.status = "sent";
  model.state.decisions.api = { status: "dismissed", text: "" };
  const { blocks, deferred } = plan(model);
  assert.deepEqual(ids(blocks.filter((b) => b.type === "queue")), [
    "question",
    "invite",
    "docs",
  ]);
  assert.deepEqual(ids(deferred), ["cleanup"]);
});

test("the minimum applies to the opening, not the ticket estimate", () => {
  const model = day();
  model.tickets.find((t) => t.id === "tests").minutes = 45;
  const afternoon = plan(model).blocks.find((b) => b.entry?.id === "tests");
  assert.equal(afternoon.start, 13 * 60);
  assert.equal(afternoon.end, 13 * 60 + 45);
  model.state.minFocus = 91;
  assert.equal(plan(model).totals.focus, 120);
  assert.ok(ids(plan(model).deferred).includes("tests"));
});

test("reserves a percentage of free time, counting overlapping commitments only once", () => {
  const model = day();
  model.meetings.push({ id: "handoff", start: "11:29", end: "12:05" });
  assert.equal(plan(model).reserved, 45);
  model.state.buffer = 0;
  assert.deepEqual(ids(plan(model).deferred), ["cleanup"]);
  model.state.buffer = 100;
  assert.equal(plan(model).totals.open, 299);
  assert.equal(
    plan(model).deferred.length,
    model.items.length + model.tickets.length,
  );
});

function preview(model, go) {
  let elements;
  const vue = {
    defineComponent: (component) => component,
    ref: (value) => ({ value }),
    h(tag, props, children = props) {
      const text = [children]
        .flat()
        .filter((child) => typeof child === "string" && child)
        .join(" ");
      (elements[tag] ??= []).push({ text, props });
      return text;
    },
  };
  const view = today({ vue, ui: { SituateIcon: "svg" } });
  const render = view.setup({ model, go });
  return () => {
    elements = {};
    render();
    return elements;
  };
}

test("the morning action follows the first pending item and staging opens standup", () => {
  const model = day();
  model.alerts.push({
    id: "staging",
    title: "Staging access is still missing",
    page: "meetings",
    target: "daily",
  });
  const visits = [];
  const render = preview(model, (...target) => visits.push(target));
  const click = (text) =>
    render()
      .button.find((b) => b.text === text)
      .props.onClick();
  const header = render().header[0].text;
  assert.match(header, /Good morning, Alex\./);
  assert.match(
    header,
    /Sarah needs your review before standup in 15 minutes\./,
  );
  assert.match(header, /Your draft comment is ready\./);
  click("Open review");
  model.state.decisions.migration = { status: "draft", text: "" };
  assert.doesNotMatch(render().header[0].text, /comment is ready/);
  const standup = render().button.find((b) =>
    b.text.includes(model.alerts[0].title),
  );
  assert.match(standup.text, /Standup/);
  standup.props.onClick();
  model.alerts = [];
  model.state.decisions.migration = { status: "sent" };
  assert.doesNotMatch(render().header[0].text, /Sarah/);
  assert.ok(!render().button.some((b) => b.text.includes("Staging")));
  click("Open reply");
  model.state.buffer = 100;
  click("Open brief");
  assert.deepEqual(visits, [
    ["queue", "migration"],
    ["meetings", "daily"],
    ["queue", "question"],
    ["meetings", "daily"],
  ]);
});

test("the schedule groups adjacent replies and shows later work on request", () => {
  const model = day();
  model.state.buffer = 0;
  const render = preview(model);
  const initial = render();
  assert.deepEqual(
    initial.time.map((t) => t.text),
    ["08:45", "09:00", "09:15", "11:15", "11:30", "12:00", "13:00", "14:30"],
  );
  assert.match(initial.ol[0].text, /11:15 Reply to Ben and Lisa 11:30 Design/);
  assert.match(initial.ol[0].text, /14:30 Refinement$/);
  assert.equal(initial.summary[0].text, "Deferred (1)");
  const toggle = initial.button.find((b) => b.text === "Show full schedule");
  assert.equal(toggle.props["aria-expanded"], false);
  toggle.props.onClick();
  const full = render();
  assert.match(full.ol[0].text, /15:30 Review Mina’s changes 16:00 Pairing/);
  full.button.find((b) => b.text === "Show less").props.onClick();
  assert.equal(render().ol[0].text, initial.ol[0].text);
});
