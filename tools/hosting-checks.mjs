import { spawnSync } from "node:child_process";
import { readFileSync } from "node:fs";

const hosting = "infrastructure/production";
const blueGreen = `${hosting}/blue-green`;
const shared = `${hosting}/immutable`;
const tests = [
  `${hosting}/hosting-deployment.test.mjs`,
  `${blueGreen}/deliver.test.mjs`,
];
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
  ...[shared, blueGreen, `${blueGreen}/app`, `${blueGreen}/state`].map(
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
    `${blueGreen}/app/compose.yaml`,
    "config",
    "--no-interpolate",
    "--quiet",
  ],
  ["shellcheck", `${shared}/state.sh`, `${shared}/website-ssh.sh`],
];
if (process.argv.length !== 2)
  throw new Error("Usage: node tools/hosting-checks.mjs");
for (const [command, ...args] of commands) {
  const result = spawnSync(command, args, { stdio: "inherit" });
  if (result.error) throw result.error;
  if (result.status !== 0) process.exit(result.status ?? 1);
}
