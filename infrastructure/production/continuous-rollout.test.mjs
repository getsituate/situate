import assert from "node:assert/strict";
import { test } from "node:test";
import { rollOut, rolloutSteps } from "./continuous-rollout.mjs";

function fixture(failure) {
  const calls = [];
  const driver = {
    async preflight() {
      calls.push("preflight");
    },
    async perform(step) {
      calls.push(step);
      if (step === failure) throw new Error("injected failure");
      return { verified: true };
    },
  };
  const gate = {
    async begin() {
      calls.push("begin");
      if (failure === "begin") throw new Error("unresolved deployment");
    },
    async succeed() {
      calls.push("success");
    },
  };
  return { calls, run: () => rollOut("unused", driver, gate) };
}

test("the gate precedes staging and success follows final verification", async () => {
  const { calls, run } = fixture();
  await run();
  assert.deepEqual(calls, [
    "preflight",
    "qualify",
    "rehearse",
    "begin",
    "stage",
    "prepare",
    "fence",
    "detach",
    "attach",
    "verifyCandidate",
    "route",
    "verifyPublic",
    "resume",
    "retire",
    "success",
  ]);
});

test("failed qualification and rehearsal never create a production deployment record", async () => {
  for (const failure of ["qualify", "rehearse"]) {
    const { calls, run } = fixture(failure);
    await assert.rejects(run(), new RegExp(`stopped at ${failure}`));
    assert.deepEqual(calls, [
      "preflight",
      ...rolloutSteps.slice(0, rolloutSteps.indexOf(failure) + 1),
    ]);
  }
});

test("an unresolved deployment or failed stage leaves the old host alone", async () => {
  for (const failure of ["begin", "stage", "prepare"]) {
    const { calls, run } = fixture(failure);
    const stoppedAt = failure === "begin" ? "open-deployment" : failure;
    await assert.rejects(run(), new RegExp(`stopped at ${stoppedAt}`));
    assert.ok(!calls.includes("fence") && !calls.includes("success"));
    assert.equal(calls.includes("stage"), failure !== "begin");
  }
});

test("a failed handoff, public check or retirement stops without advancing the gate", async () => {
  for (const failure of [
    "detach",
    "attach",
    "verifyCandidate",
    "route",
    "verifyPublic",
    "resume",
    "retire",
  ]) {
    const { calls, run } = fixture(failure);
    await assert.rejects(run(), new RegExp(`stopped at ${failure}`));
    assert.equal(calls.at(-1), failure);
    assert.ok(!calls.includes("success"));
    if (failure !== "retire") assert.ok(!calls.includes("retire"));
    if (!["resume", "retire"].includes(failure))
      assert.ok(!calls.includes("resume"));
  }
});
