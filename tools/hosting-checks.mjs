import { spawnSync } from "node:child_process";
import { readFileSync } from "node:fs";

const hosting = "infrastructure/production";
const immutable = `${hosting}/immutable`;
const scripts = ["bake", "state", "verify-boot", "website-ssh"].map(
  (name) => `${immutable}/${name}.sh`,
);
const tests = [
  "infrastructure/backend/verify-target.test.mjs",
  `${hosting}/blue-green/deliver.test.mjs`,
  ...["continuous-rollout", "hosting-deployment"].map(
    (name) => `${hosting}/${name}.test.mjs`,
  ),
  ...["continuous-deploy", "enrollment", "hosting-inventory", "probe"].map(
    (name) => `${immutable}/${name}.test.mjs`,
  ),
];
const blueGreen = `${hosting}/blue-green`;
const images = ["compose", "postgres"].flatMap((name) =>
  [
    ...readFileSync(`${blueGreen}/state/${name}.yaml`, "utf8").matchAll(
      /^ {4}image: ((?:nginx|caddy|postgres:17-alpine)@sha256:[0-9a-f]{64})$/gm,
    ),
  ].map((match) => match[1]),
);
if (images.length !== 3) throw new Error("Missing pinned hosting test images.");
const commands = [
  [process.execPath, "--test", ...tests],
  ...(process.env.GITHUB_ACTIONS === "true"
    ? images.map((image) => ["docker", "pull", image])
    : []),
  ...[immutable, blueGreen, `${blueGreen}/app`, `${blueGreen}/state`].map(
    (directory) => [
      "python3",
      "-B",
      "-m",
      "unittest",
      "discover",
      "-s",
      directory,
    ],
  ),
  [
    "docker",
    "compose",
    "--env-file",
    "/dev/null",
    "-f",
    "infrastructure/backend/host/compose.yaml",
    "config",
    "--no-interpolate",
    "--quiet",
  ],
  ["docker", "compose", "-f", `${immutable}/compose.yaml`, "config", "--quiet"],
  ["shellcheck", ...scripts],
];
if (process.argv.length !== 2)
  throw new Error("Usage: node tools/hosting-checks.mjs");
for (const [command, ...args] of commands) {
  const result = spawnSync(command, args, { stdio: "inherit" });
  if (result.error) throw result.error;
  if (result.status !== 0) process.exit(result.status ?? 1);
}
