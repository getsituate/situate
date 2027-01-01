import assert from "node:assert/strict";
import test from "node:test";
import { meetings } from "./workspace/.situate/plugins/engineering-radar/code/meetings.js";

function fixture(save) {
  const slot = (id, start, end) => ({
    id,
    title: id,
    start,
    end,
    people: ["Mina"],
    sections: [{ title: "Today", lines: ["I’ll test the retry."] }],
    evidence: [{ label: "Calendar", text: "Discuss the test plan." }],
  });
  const props = {
    model: {
      meetings: [
        slot("design", "11:30", "12:00"),
        slot("daily", "09:00", "09:15"),
      ],
      state: { notes: { design: "Check the rollout plan." } },
    },
    selection: "",
    busy: false,
    go(page, id) {
      assert.equal(page, "meetings");
      props.selection = id;
    },
    save,
  };
  let controls;
  const page = meetings({
    vue: {
      defineComponent: (component) => component,
      reactive: (value) => value,
      h(type, attrs, children) {
        if (type === "details") {
          controls.disclosures.set(attrs.label, children);
          if (attrs.open) children();
        }
        if (type === "p") controls.lines.push(children ?? attrs);
        if (type === "textarea") controls.note = attrs;
        if (attrs.role === "status") controls.status = children;
        if (type !== "button") return;
        if (attrs.class === "er-link") controls.resolve = attrs;
        else if (attrs.key) controls.slots.set(attrs.key, attrs);
        else controls.save = attrs;
      },
    },
    ui: { SituateTextarea: "textarea", SituateDisclosure: "details" },
  });
  const render = page.setup(props);
  function read() {
    controls = { slots: new Map(), disclosures: new Map(), lines: [] };
    render();
    return controls;
  }
  function editor() {
    const view = read();
    const open =
      view.disclosures.get("Take notes") ?? view.disclosures.get("View notes");
    open();
    return view;
  }
  const type = (text) => editor().note["onUpdate:modelValue"](text);
  return { props, read, editor, type };
}

test("the daily brief leaves notes and sources behind disclosures", () => {
  const { read } = fixture(assert.fail);
  const daily = read();
  assert.deepEqual(daily.lines, ["I’ll test the retry."]);
  assert.deepEqual(
    [...daily.disclosures.keys()],
    ["Take notes", "View sources"],
  );
  assert.equal(daily.note, undefined);
  daily.disclosures.get("View sources")();
  assert.equal(daily.lines.at(-1), "Discuss the test plan.");
  assert.equal(daily.note, undefined);

  daily.slots.get("design").onClick();
  const design = read();
  assert.ok(design.lines.includes("Attendees: Mina"));
  design.disclosures.get("View notes")();
  assert.equal(design.note.modelValue, "Check the rollout plan.");
});

test("marking staging resolved updates only access, not an unsaved note", async () => {
  const { props, read, editor, type } = fixture(async (patch) => {
    assert.deepEqual(patch, { access: true });
    Object.assign(props.model.state, patch);
    return true;
  });
  props.model.meetings[1].sections.push({
    title: "Blocker",
    lines: ["I need staging."],
    staging: true,
  });
  type("Check access with Nora.");
  await read().resolve.onClick();
  assert.equal(props.model.state.access, true);
  assert.equal(editor().note.modelValue, "Check access with Nora.");
  props.model.accessFromSlack = true;
  assert.equal(read().resolve, undefined);
});

test("switching meetings keeps each draft separate", async () => {
  const { props, read, editor, type } = fixture(async (patch) => {
    assert.deepEqual(patch, {
      notes: { daily: "Ask about retries.", design: "Check the rollout plan." },
    });
    Object.assign(props.model.state, patch);
    return true;
  });
  assert.deepEqual([...read().slots.keys()], ["daily", "design"]);
  assert.equal(read().slots.get("daily")["aria-current"], "true");
  type("Ask about retries.");
  read().slots.get("design").onClick();
  type("");
  props.selection = "daily";
  assert.equal(editor().note.modelValue, "Ask about retries.");
  assert.equal(editor().status, "Unsaved");
  await editor().save.onClick();
  assert.ok(read().disclosures.has("View notes"));
  assert.equal(editor().status, "Saved");
  assert.equal(editor().save.disabled, true);
  props.selection = "design";
  assert.equal(editor().note.modelValue, "");
  assert.equal(editor().save.disabled, false);
});

test("edits survive delayed and failed saves", async () => {
  const result = Promise.withResolvers();
  const changes = [];
  const { props, editor, type } = fixture(async (patch) => {
    changes.push(patch);
    if (changes.length > 1) return false;
    await result.promise;
    Object.assign(props.model.state, patch);
    return true;
  });
  type("First draft");
  const saving = editor().save.onClick();
  assert.equal(editor().status, "Saving…");
  type("Revised draft");
  await editor().save.onClick();
  assert.equal(changes.length, 1);
  props.selection = "design";
  result.resolve();
  await saving;
  assert.equal(props.model.state.notes.daily, "First draft");
  props.selection = "daily";
  assert.equal(editor().note.modelValue, "Revised draft");
  props.busy = true;
  assert.equal(editor().save.disabled, true);
  props.busy = false;
  await editor().save.onClick();
  assert.equal(changes[1].notes.daily, "Revised draft");
  assert.equal(editor().status, "Unsaved");
  assert.equal(editor().note.modelValue, "Revised draft");
  assert.equal(editor().save.disabled, false);
});
