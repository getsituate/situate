import { createHash } from "node:crypto";
import { appendFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { hostingReadiness } from "../production/hosting-deployment.mjs";
import {
  discoverProduction,
  hetzner,
} from "../production/immutable/hosting-inventory.mjs";

function binding(operation, serverHash, volume) {
  return createHash("sha256")
    .update(JSON.stringify([operation, serverHash, volume]))
    .digest("hex");
}

export async function verifyTarget(
  env,
  args,
  { ready = hostingReadiness, discover = discoverProduction } = {},
) {
  const volume = env.BACKEND_VOLUME_ID;
  if (!/^[1-9][0-9]{0,14}$/.test(volume ?? "")) throw new Error();
  const status = await ready({ token: env.GH_TOKEN, revision: env.GITHUB_SHA });
  if (!status.ready || !Number.isSafeInteger(status.deploymentId))
    throw new Error();

  if (args.length === 1 && args[0] === "--inventory") {
    const { get } = hetzner(env.HCLOUD_TOKEN);
    const { host } = await discover({ get }, volume);
    return binding(
      status.deploymentId,
      createHash("sha256").update(host.serverId).digest("hex"),
      host.backendVolumeId,
    );
  }
  if (args.length) throw new Error();
  if (
    !/^[a-f0-9]{64}$/.test(env.BACKEND_SERVER_HASH ?? "") ||
    binding(status.deploymentId, env.BACKEND_SERVER_HASH, volume) !==
      env.BACKEND_BINDING
  )
    throw new Error();
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  try {
    const digest = await verifyTarget(process.env, process.argv.slice(2));
    if (digest)
      appendFileSync(process.env.GITHUB_OUTPUT, `binding=${digest}\n`);
  } catch {
    console.error(
      "Cannot confirm the approved backend host, volume and hosting operation.",
    );
    process.exitCode = 1;
  }
}
