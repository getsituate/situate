import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import test from "node:test";
import { runInNewContext } from "node:vm";

const window = {};
runInNewContext(
  await readFile(
    new URL(
      "../app/src-tauri/tests/support/sync-smoke-publication.js",
      import.meta.url,
    ),
    "utf8",
  ),
  { window },
);
const observe = window.waitForSyncSmokePublication;

function fixture() {
  const stages = [];
  let receive;
  let reads = 0;
  let stopped = false;
  return {
    stages,
    emit: (scope) => receive(scope),
    get reads() {
      return reads;
    },
    get stopped() {
      return stopped;
    },
    options: {
      scope: "source",
      listen: async (callback) => {
        receive = callback;
        return () => {
          stopped = true;
        };
      },
      start: async () => {
        assert.equal(typeof receive, "function");
      },
      readDialog: () => ({}),
      readStatus: async () => {
        reads++;
        return { kind: "status", status: "published" };
      },
      report: (category) => {
        stages.push(category);
      },
    },
  };
}

test("waits for the matching native event and closed modal before the single durable read", async () => {
  const sample = fixture();
  let open = true;
  await observe({
    ...sample.options,
    readDialog: () => ({ confirmationOpen: open }),
    wait: async (probe, message) => {
      if (message === "First upload was not confirmed") {
        assert.equal(await probe(), true);
        return;
      }
      sample.emit("unrelated");
      assert.equal(await probe(), false);
      sample.emit("source");
      assert.equal(await probe(), false);
      assert.equal(sample.reads, 0);
      open = false;
      assert.equal(await probe(), true);
    },
  });
  assert.equal(sample.reads, 1);
  assert.equal(sample.stopped, true);
  assert.deepEqual(sample.stages, [
    "waiting-event-confirmation-open",
    "published-event-confirmation-open",
    "published-event-no-dialog",
    "status-published",
  ]);
});

test("a publication event followed by a busy status read waits for confirmation", async () => {
  const sample = fixture();
  let status = "pending";
  await observe({
    ...sample.options,
    readStatus: async () => ({ kind: "status", status }),
    wait: async (probe, message) => {
      if (message === "First upload did not complete") {
        sample.emit("source");
        assert.equal(await probe(), true);
        return;
      }
      assert.equal(await probe(), false);
      status = "published";
      assert.equal(await probe(), true);
    },
  });
  assert.deepEqual(sample.stages, [
    "published-event-no-dialog",
    "status-pending",
    "status-published",
  ]);
});

test("a visible upload error or event timeout does not read the journal", async () => {
  for (const errorOpen of [true, false]) {
    const sample = fixture();
    await assert.rejects(
      observe({
        ...sample.options,
        readDialog: () => ({ errorOpen }),
        wait: async (probe) => {
          assert.equal(await probe(), false);
          throw Object.assign(new Error("No publication event"), {
            name: "NativeSmokeTimeout",
          });
        },
      }),
      errorOpen ? /reported an error/ : /No publication event/,
    );
    assert.equal(sample.reads, 0);
    assert.equal(sample.stopped, true);
    assert.deepEqual(
      sample.stages,
      errorOpen
        ? ["waiting-event-error-dialog"]
        : ["waiting-event-no-dialog", "wait-timeout"],
    );
  }
});

test("a completion event cannot replace durable published status and status failures stay redacted", async () => {
  for (const mode of ["rejected", "pending", "invalid"]) {
    const sample = fixture();
    const sensitive = "synthetic private input";
    await assert.rejects(
      observe({
        ...sample.options,
        wait: async (probe, message) => {
          if (message === "First upload was not confirmed") {
            assert.equal(await probe(), false);
            throw new Error(message);
          }
          sample.emit("source");
          assert.equal(await probe(), true);
        },
        readStatus: async () => {
          if (mode === "rejected") throw new Error(sensitive);
          return {
            kind: "status",
            status: mode === "pending" ? "pending" : sensitive,
          };
        },
      }),
      mode === "rejected"
        ? /Could not read the publication status/
        : /not confirmed/,
    );
    assert.equal(sample.stopped, true);
    assert.equal(
      sample.stages.at(-1),
      {
        rejected: "status-read-failed",
        pending: "status-pending",
        invalid: "status-unexpected",
      }[mode],
    );
    assert.equal(
      sample.stages.some((stage) => stage.includes(sensitive)),
      false,
    );
  }
});
