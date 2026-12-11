import assert from "node:assert/strict";
import test from "node:test";
import { bootstrapData } from "./continuous-deploy.mjs";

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
