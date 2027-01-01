#!/usr/bin/env node
import { spawnSync } from "node:child_process";
import { cpSync, mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { build } from "../../website/site.mjs";
import { childEnvironment } from "./config.mjs";

const directory = fileURLToPath(new URL("./", import.meta.url));

export function run(command, args) {
  const result = spawnSync(command, args, {
    env: childEnvironment(),
    stdio: "inherit",
  });
  if (result.error || result.status !== 0)
    throw new Error(
      `${command} failed (${result.status ?? "could not start"}).`,
    );
}

export async function stage(destination) {
  await build(join(destination, "site"));
  for (const file of ["compose.yaml", "nginx.conf"])
    cpSync(join(directory, "docker", file), join(destination, file));
}

export async function main(args = process.argv.slice(2)) {
  if (args.length !== 1 || args[0] !== "check")
    throw new Error("Usage: node infrastructure/website/deploy.mjs check");
  const staging = mkdtempSync(join(tmpdir(), "situate-website-"));
  try {
    await stage(staging);
    run("docker", [
      "compose",
      "-f",
      join(staging, "compose.yaml"),
      "config",
      "--quiet",
    ]);
    console.log("Website build and Compose configuration are valid.");
  } finally {
    rmSync(staging, { recursive: true, force: true });
  }
}

if (
  process.argv[1] &&
  import.meta.url === pathToFileURL(process.argv[1]).href
) {
  try {
    await main();
  } catch (error) {
    console.error(error.message);
    process.exitCode = 1;
  }
}
