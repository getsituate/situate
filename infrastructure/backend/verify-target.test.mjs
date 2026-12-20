import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import test from "node:test";
import { verifyTarget } from "./verify-target.mjs";

const ready = async () => ({ ready: true, deploymentId: 7 });
const inventory = { HCLOUD_TOKEN: "synthetic", BACKEND_VOLUME_ID: "22" };
const discover = async (api, volume) => {
  assert.deepEqual(Object.keys(api), ["get"]);
  assert.equal(volume, "22");
  return { host: { serverId: "11", backendVolumeId: volume } };
};

test("only the inventory job needs a cloud credential", async () => {
  const digest = await verifyTarget(inventory, ["--inventory"], {
    ready,
    discover,
  });
  assert.match(digest, /^[a-f0-9]{64}$/);
  const env = {
    BACKEND_BINDING: digest,
    BACKEND_VOLUME_ID: "22",
    BACKEND_SERVER_HASH: createHash("sha256").update("11").digest("hex"),
  };
  await verifyTarget(env, [], { ready });
  for (const change of [
    { BACKEND_BINDING: "" },
    { BACKEND_VOLUME_ID: "23" },
    { BACKEND_SERVER_HASH: "a".repeat(64) },
    { BACKEND_SERVER_HASH: "" },
  ])
    await assert.rejects(verifyTarget({ ...env, ...change }, [], { ready }));

  for (const status of [{ ready: false }, { ready: true, deploymentId: 8 }])
    await assert.rejects(verifyTarget(env, [], { ready: async () => status }));
});

test("incomplete inventory inputs cannot produce a binding", async () => {
  for (const change of [{ HCLOUD_TOKEN: "" }, { BACKEND_VOLUME_ID: "" }])
    await assert.rejects(
      verifyTarget({ ...inventory, ...change }, ["--inventory"], {
        ready,
        discover,
      }),
    );
  await assert.rejects(
    verifyTarget(inventory, ["--inventory"], {
      ready: async () => ({ ready: false }),
      discover,
    }),
  );
});
