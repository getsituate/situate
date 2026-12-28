import assert from "node:assert/strict";
import test from "node:test";
import { createHash } from "node:crypto";
import { rollOut } from "../continuous-rollout.mjs";
import {
  bootstrapData,
  deploymentDiagnostic,
  replacementSteps,
} from "./continuous-deploy.mjs";

const operator = `ssh-ed25519 ${"A".repeat(68)}`;
const publisher = `ssh-ed25519 ${"B".repeat(68)}`;

test("boot data contains only separate public keys and the per-host enrollment capability", () => {
  const capability = "a".repeat(64);
  const data = bootstrapData(operator, publisher, capability);
  assert.ok(data.startsWith("#cloud-config\n"));
  assert.ok(data.includes(`content: ${JSON.stringify(capability)}`));
  assert.ok(data.includes(JSON.stringify(operator)));
  assert.ok(data.includes(JSON.stringify(publisher)));
  assert.match(data, /ssh_pwauth: false/);
  assert.doesNotMatch(data, /_VALUE|TF_TOKEN|PRIVATE KEY/);
  assert.throws(
    () => bootstrapData(operator, operator, capability),
    /Invalid bootstrap identities/,
  );
  assert.throws(
    () => bootstrapData(operator, publisher, "invalid"),
    /Invalid bootstrap identities/,
  );
});

const revision = "a".repeat(40);
const suspension = "d".repeat(64);
const scope = `sha256:${"e".repeat(64)}`;
const admin = `sha256:${"c".repeat(64)}`;
const forward = `admin-v1:${revision}:${scope}:${admin}`;
const reverse = `admin-v1:${revision}:${admin}:${scope}`;
const backend = "sudo -n /usr/local/lib/situate/backend-host.py";
const digest = "f".repeat(64);
const evidence = JSON.stringify({
  siteSha256: digest,
  downloadSha256: digest,
  updateSha256: digest,
});
const suspend = `old ${backend} suspend 22 ${scope} sha256:${createHash("sha256").update(evidence).digest("hex")}`;

function replacement({
  enabled = true,
  token = suspension,
  installed = scope,
  expectedScope = scope,
  candidateScope = expectedScope,
  approval,
  eventName = "workflow_dispatch",
  attempt = "1",
  fail,
  staleReceiptAt,
} = {}) {
  let receiptChecks = 0;
  const calls = [];
  const receipts = [];
  const ids = enabled
    ? { volumeId: "21", backendVolumeId: "22" }
    : { volumeId: "21" };
  const previous = { ipv4: "192.0.2.1", ...ids };
  const candidate = { ipv4: "192.0.2.2", serverId: "20", ...ids };
  const record = (event) => {
    calls.push(event);
    if (
      event === fail ||
      (fail === "after unlock" &&
        calls.includes("unlock") &&
        event === `new ${backend} check 22`)
    )
      throw new Error("interrupted");
    return {};
  };
  const driver = replacementSteps({
    previous,
    revision,
    expectedScope,
    approval,
    event: { GITHUB_EVENT_NAME: eventName, GITHUB_RUN_ATTEMPT: attempt },
    observe: () => {},
    verifyHttps(host) {
      if (enabled && host === previous) record("verify old website");
    },
    ssh(host, command, options) {
      const target = host === previous.ipv4 ? "old" : "new";
      if (options?.input) receipts.push(options.input);
      if (command.includes("state.sh evidence")) return evidence;
      if (command.startsWith("sudo -n sha256sum"))
        return createHash("sha256")
          .update(++receiptChecks === staleReceiptAt ? "stale" : receipts[1])
          .digest("hex");
      if (command.includes("systemctl start situate-serving.service"))
        record(`${target} start website`);
      if (command.startsWith(backend)) {
        record(`${target} ${command}`);
        if (command.startsWith(`${backend} scope`))
          return target === "old" ? installed : candidateScope;
        if (command.includes(" suspend ")) return token;
      }
      if (command.includes("recover.py arm"))
        record(`${target} ${command.split("recover.py ")[1]}`);
      if (command.startsWith("curl ")) return "204";
      return "";
    },
    handoff: {
      detach: () => record("detach"),
      attach: () => record("attach"),
      route: () => record("route"),
      verify: () => record("verify"),
      retire(host, verify) {
        assert.deepEqual(host, candidate);
        verify();
        record("unlock");
        verify();
        return record("delete");
      },
    },
  });
  const run = () =>
    rollOut(
      null,
      {
        preflight() {},
        perform(step, j) {
          if (step === "stage") return { candidate };
          if (["rehearse", "prepare"].includes(step)) return {};
          return driver.perform(step, j);
        },
      },
      {
        begin: () => "operation",
        succeed: () => record("success"),
      },
    );
  return { calls, receipts, run };
}

test("single-volume replacements need no backend commands or receipt fields", async () => {
  const { calls, receipts, run } = replacement({ enabled: false });
  await run();
  assert.deepEqual(calls, [
    "detach",
    "attach",
    "new start website",
    "route",
    "verify",
    "unlock",
    "delete",
    "new arm 20 21",
    "success",
  ]);
  assert.doesNotMatch(receipts[0], /backendVolumeId/);
});

test("suspension precedes detach and the restored backend passes checks before routing and deletion", async () => {
  const { calls, receipts, run } = replacement({ eventName: "push" });
  await run();
  const check = `new ${backend} check 22`;
  assert.deepEqual(calls, [
    `old ${backend} scope`,
    `new ${backend} scope`,
    `old ${backend} fence 22 ${scope}`,
    "verify old website",
    suspend,
    "detach",
    "attach",
    "new start website",
    `new ${backend} resume 22 ${suspension}`,
    check,
    check,
    "route",
    check,
    "verify",
    check,
    "unlock",
    check,
    "delete",
    "new arm 20 21 22",
    "success",
  ]);
  assert.equal(receipts.length, 2);
  assert.equal(receipts[0], receipts[1]);
  assert.equal(JSON.parse(receipts[0]).backendSuspension, suspension);
  const { previous, candidate } = JSON.parse(receipts[0]);
  for (const host of [previous, candidate]) {
    assert.equal(host.volumeId, "21");
    assert.equal(host.backendVolumeId, "22");
  }
});

test("an uncertain retirement never authorizes recovery on either host", async () => {
  const { run, calls } = replacement({ fail: "delete" });
  await assert.rejects(run(), /stopped at retire/);
  assert.equal(calls.at(-1), "delete");
});

test("a stale receipt blocks transfer, startup, routing, publication and retirement", async () => {
  for (const [index, [step, action]] of [
    ["detach", "detach"],
    ["verifyCandidate", "new start website"],
    ["route", "route"],
    ["resume", "verify"],
    ["retire", "unlock"],
  ].entries()) {
    const { run, calls } = replacement({ staleReceiptAt: index + 1 });
    await assert.rejects(run(), new RegExp(`stopped at ${step}`));
    assert.ok(!calls.includes(action));
    assert.ok(!calls.includes("delete"));
    assert.ok(!calls.includes("success"));
  }
});

test("lost backend health blocks predecessor deletion", async () => {
  const { run, calls } = replacement({ fail: "after unlock" });
  await assert.rejects(run(), /stopped at retire/);
  assert.ok(calls.includes("unlock"));
  assert.ok(!calls.includes("delete"));
  assert.ok(!calls.includes("success"));
});

test("an ingress change needs a fresh manual approval before staging", async () => {
  for (const options of [
    { approval: "" },
    { approval: reverse },
    { approval: forward.replace("v1", "v2") },
    { approval: forward.replace(revision, "b".repeat(40)) },
    { approval: forward + "; extra" },
    { eventName: "push" },
    { attempt: "2" },
    { installed: admin },
    { installed: "invalid" },
    { expectedScope: scope },
    { enabled: false },
  ]) {
    const { run, calls } = replacement({
      approval: forward,
      expectedScope: admin,
      ...options,
    });
    await assert.rejects(run(), (error) => {
      assert.match(error.message, /stopped at qualify/);
      if (options.enabled !== false) {
        const diagnostic = deploymentDiagnostic(error);
        assert.match(diagnostic, /new manual run/);
        assert.doesNotMatch(diagnostic, /sha256:|extra/);
      }
      return true;
    });
    assert.deepEqual(
      calls,
      options.enabled === false ? [] : [`old ${backend} scope`],
    );
  }
});

test("approved forward and reverse moves bind both receipts and all transfer commands", async () => {
  for (const [installed, expectedScope, approval] of [
    [scope, admin, forward],
    [admin, scope, reverse],
  ]) {
    const { run, calls, receipts } = replacement({
      installed,
      expectedScope,
      approval,
    });
    await run();
    assert.deepEqual(calls.slice(0, 10), [
      `old ${backend} scope`,
      `old ${backend} verify-ingress 22 ${expectedScope} ${approval}`,
      `new ${backend} scope ${approval}`,
      `old ${backend} fence 22 ${expectedScope} ${approval}`,
      "verify old website",
      `${suspend.replace(scope, expectedScope)} ${approval}`,
      "detach",
      "attach",
      "new start website",
      `new ${backend} resume 22 ${suspension} ${approval}`,
    ]);
    assert.equal(receipts[0], receipts[1]);
    assert.equal(JSON.parse(receipts[0]).backendIngress, approval);
    assert.equal(calls.at(-1), "success");
  }
});

test("unsupported tooling, candidate drift and failed ingress resume stop the handoff", async () => {
  for (const [options, stage] of [
    [
      { fail: `old ${backend} verify-ingress 22 ${admin} ${forward}` },
      "qualify",
    ],
    [{ candidateScope: scope }, "fence"],
    [{ fail: `new ${backend} scope ${forward}` }, "fence"],
    [
      { fail: `new ${backend} resume 22 ${suspension} ${forward}` },
      "verifyCandidate",
    ],
  ]) {
    const { run, calls } = replacement({
      expectedScope: admin,
      approval: forward,
      ...options,
    });
    await assert.rejects(run(), new RegExp(`stopped at ${stage}`));
    assert.equal(calls.includes("detach"), stage === "verifyCandidate");
    assert.ok(!calls.includes("route"));
    assert.ok(!calls.includes("delete"));
  }
});

test("invalid candidate configuration evidence stops before freezing the old host", async () => {
  for (const candidateScope of ["", suspension, scope + " extra"]) {
    const { run, calls } = replacement({ candidateScope });
    await assert.rejects(run(), /stopped at fence/);
    assert.deepEqual(calls, [`old ${backend} scope`, `new ${backend} scope`]);
  }
});

test("an invalid suspension result or failed backend operation leaves the deployment open", async () => {
  for (const token of ["", suspension.toUpperCase(), `${suspension} extra`]) {
    const { run, calls } = replacement({ token });
    await assert.rejects(run(), /stopped at fence/);
    assert.ok(!calls.includes("detach"));
  }
  for (const fail of [
    `old ${backend} fence 22 ${scope}`,
    "verify old website",
    suspend,
    `new ${backend} resume 22 ${suspension}`,
    `new ${backend} check 22`,
  ]) {
    const { run, calls } = replacement({ fail });
    await assert.rejects(run(), /interrupted/);
    assert.equal(calls.at(-1), fail);
    assert.ok(!calls.includes("route"));
  }
});
