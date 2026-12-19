import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import test from "node:test";
import { runInNewContext } from "node:vm";

const source = await readFile(
  new URL(
    "../app/src-tauri/tests/support/creation-handoff-smoke.js",
    import.meta.url,
  ),
  "utf8",
);

async function journey({
  secondary = false,
  initialCurrent = false,
  replaceWindow = false,
  resizeOnOpen = false,
  dictationSupported = true,
  handoff = "create",
} = {}) {
  let focused = false;
  let editingInert = false;
  let awaitingRename = false;
  const reopened = handoff === "reopen" && initialCurrent;
  let fullscreen = reopened;
  let leavingFullscreen = false;
  let restoringSize = 0;
  let resized = false;
  let screen = reopened ? "providers" : "entry";
  let current = initialCurrent
    ? { id: "created", name: "Orange garden" }
    : null;
  let providerSelections = 0;
  let waitingForChild = false;
  let childSteps = 0;
  let childReady = false;
  let childClosed = false;
  let ready = 0;
  let report;
  const activations = [];
  const accent = secondary ? "cobalt" : "tangerine";
  const background = secondary ? "rgb(48, 92, 244)" : "rgb(255, 135, 77)";
  const foreground = secondary ? "rgb(255, 254, 250)" : "rgb(48, 32, 62)";
  const label = secondary ? "workspace-1" : "main";
  const name = {
    value: "",
    disabled: false,
    isConnected: true,
    focus() {},
    closest: (selector) =>
      selector === "[inert]" && editingInert ? element : null,
    dispatchEvent() {
      assert.equal(editingInert, false, "edited during the setup transition");
    },
  };
  const element = { closest: () => null, dataset: {}, inert: false };
  const quitFeedback = {
    open: false,
    querySelector(selector) {
      if (selector === '[role="alert"]')
        return { textContent: "Close the workspace before quitting." };
      if (selector === "button")
        return { click: () => (quitFeedback.open = false) };
      return null;
    },
  };
  const button = (text, click) => ({
    disabled: false,
    click,
    closest: () => null,
    cloneNode: () => ({
      querySelectorAll: () => [],
      querySelector: () => null,
      textContent: text,
    }),
  });
  const create = button("Create a workspace", () => {
    screen = "create";
  });
  const confirm = button("Create workspace", () => {
    current = { id: "draft", name: name.value };
    screen = "access";
  });
  const back = button("Back", () => {
    screen = "edit";
    editingInert = true;
  });
  const next = button("Continue", () => {
    awaitingRename = true;
    focused = false;
    current = { id: "created", name: name.value };
    screen = "access";
  });
  const provider = button("OpenAI-compatible server", () => {
    assert.equal(focused, !reopened);
    providerSelections++;
    screen = "access";
    focused = false;
  });
  const state = () => ({
    label,
    title: current ? `${current.name} — Situate Smoke` : "Situate Smoke",
    process: 1,
    identity: replaceWindow && current ? "replaced" : "original",
    navigations: 1,
    size: { width: resized ? 900 : restoringSize ? 1024 : 768, height: 800 },
    windows: secondary ? ["main", "workspace-1"] : ["main"],
    visible: true,
    focused,
    fullscreen,
  });
  const invoke = async (command, args) => {
    switch (command) {
      case "workspace_snapshot":
        awaitingRename = false;
        return {
          ready: true,
          current,
          onboarding: !!current,
          onboardingFlow: current ? "firstDay" : null,
          open: current
            ? [
                current,
                ...(childReady && !childClosed ? [{ id: "second" }] : []),
              ]
            : [],
        };
      case "smoke_window_state":
        if (args?.focus) {
          assert.ok(!awaitingRename, "refocused while observing the rename");
          assert.ok(!leavingFullscreen, "refocused during fullscreen exit");
          assert.ok(
            handoff !== "reopen" || current,
            "reopened entry stole workspace foreground",
          );
          assert.equal(
            waitingForChild,
            false,
            "primary stole the child's foreground",
          );
          activations.push(screen);
          if (!reopened) focused = true;
        }
        if (reopened && args?.fullscreen === false) {
          leavingFullscreen = true;
        } else if (leavingFullscreen) {
          fullscreen = false;
          leavingFullscreen = false;
          restoringSize = 2;
        } else if (restoringSize) {
          restoringSize--;
        } else {
          fullscreen = args?.fullscreen ?? fullscreen;
        }
        return state();
      case "dictation_snapshot":
        return { supported: dictationSupported };
      case "smoke_phase":
        return { handoff, shellReady: childReady };
      case "smoke_progress":
        return;
      case "smoke_parent":
        return { id: "synthetic-parent" };
      case "smoke_failed_creation":
        assert.equal(
          focused,
          true,
          "entry was driven without native activation",
        );
        return;
      case "appearance_snapshot":
        return { accent, revision: "saved", writable: true };
      case "first_day_load":
        return {
          record: { stage: "access" },
          revision: "first-day-revision",
          verified: false,
        };
      case "first_day_update":
        assert.equal(args.expectedRevision, "first-day-revision");
        assert.equal(args.action.type, "verified");
        return Promise.reject("onboarding.modelCheckFailed");
      case "onboarding_load":
        return { record: { step: "access", entered: false } };
      case "files_request":
        assert.equal(args.request.operation, "create");
        return { status: "saved" };
      case "smoke_shell_ready":
        ready++;
        return;
      case "workspace_action":
        if (args.action === "open") resized = resizeOnOpen;
        if (args.action === "entry") {
          waitingForChild = true;
          focused = false;
        }
        return;
      case "smoke_failure_cases":
        quitFeedback.open = true;
        return;
      case "smoke_close_window":
        childClosed = true;
        return;
      case "verify_smoke_registry":
        assert.deepEqual(
          Array.from(args.known),
          reopened ? ["created"] : ["created", "second"],
        );
        assert.deepEqual(Array.from(args.restore), ["created"]);
        return;
      case "smoke_checkpoint":
        assert.equal(args.restart, !reopened);
        return;
      case "finish_smoke_test":
        report = args.error;
        return;
      default:
        throw new Error(`Unexpected command: ${command}`);
    }
  };
  await runInNewContext(source, {
    window: {
      nativeSmokeWait: {
        invoke,
        async wait(probe, message) {
          for (let attempt = 0; attempt < 5; attempt++) {
            const result = await probe();
            if (result) return result;
            editingInert = false;
            if (waitingForChild && ++childSteps === 2) {
              childReady = true;
              waitingForChild = false;
            }
          }
          throw new Error(message);
        },
      },
    },
    document: {
      visibilityState: "visible",
      hasFocus: () => focused,
      documentElement: {
        dataset: { workspaceAccent: accent },
        style: {
          getPropertyValue: (name) => {
            if (name !== "--situate-content-accent") return "";
            return secondary ? "var(--situate-peach)" : "var(--situate-sky)";
          },
        },
      },
      querySelectorAll: (selector) => {
        if (selector === "dialog[open]")
          return quitFeedback.open ? [quitFeedback] : [];
        assert.equal(selector, "button");
        return (
          {
            entry: [create],
            create: [confirm],
            providers: [provider],
            access: [back],
            edit: [next],
          }[screen] ?? []
        );
      },
      querySelector: (selector) => {
        if (selector === "#workspace-name")
          return screen === "create" || screen === "edit" ? name : null;
        if (selector === "#workspace-parent") return { value: "/synthetic" };
        if (selector.startsWith('input[type="radio"]'))
          return { click() {}, checked: true };
        if (
          ["access", "providers"].includes(screen) &&
          [".setup-access-panel", ".setup-steps .active .badge-fill"].includes(
            selector,
          )
        )
          return element;
        if (
          screen === "access" &&
          selector === '.setup-access-panel button[type="submit"][form]'
        )
          return element;
        return null;
      },
    },
    Event: class {},
    getComputedStyle: () => ({
      backgroundColor: background,
      color: foreground,
    }),
  });
  return { report, ready, activations, childReady, providerSelections };
}

test("primary creation activates its entry but yields foreground until the second window is ready", async () => {
  const result = await journey();
  assert.equal(result.report, null);
  assert.equal(result.ready, 1);
  assert.equal(result.childReady, true);
  assert.ok(result.activations.length > 0);
});

test("the smoke test fails if dictation is unavailable on macOS", async () => {
  const result = await journey({ dictationSupported: false });
  assert.match(result.report, /Chat dictation is unavailable on this Mac/);
  assert.equal(result.ready, 0);
});

test("the reopened entry waits for registry readiness without taking workspace focus", async () => {
  const result = await journey({ handoff: "reopen" });
  assert.equal(result.report, undefined);
  assert.equal(result.ready, 0);
  assert.deepEqual(result.activations, []);
});

test("the reopened workspace waits for window size restoration without regaining native focus", async () => {
  const result = await journey({ handoff: "reopen", initialCurrent: true });
  assert.equal(result.report, null);
  assert.equal(result.providerSelections, 1);
  assert.deepEqual(result.activations, []);
});

test("opening an active workspace must not resize its restored window", async () => {
  const result = await journey({
    handoff: "reopen",
    initialCurrent: true,
    resizeOnOpen: true,
  });
  assert.match(result.report, /Creation changed window state: size/);
});

test("the secondary drives its own creation and reports readiness", async () => {
  const result = await journey({ secondary: true });
  assert.equal(result.report, undefined);
  assert.equal(result.ready, 1);
  assert.ok(result.activations.length > 0);
});

test("unexpected initial workspace ownership cannot silently skip creation", async () => {
  const result = await journey({ initialCurrent: true, secondary: true });
  assert.match(
    result.report,
    /Creation fixture started in an existing workspace/,
  );
  assert.equal(result.ready, 0);
});

test("rejects native window replacement during foreground activation", async () => {
  const result = await journey({ replaceWindow: true });
  assert.match(result.report, /Creation changed window state: identity/);
  assert.equal(result.ready, 0);
});
