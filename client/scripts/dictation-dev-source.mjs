import { existsSync, readFileSync } from "node:fs";
import { homedir } from "node:os";
import { join } from "node:path";
import config from "../app/src-tauri/tauri.conf.json" with { type: "json" };

function defaultModelSource(home) {
  const library = join(home, "Library");
  const installed = join(
    library,
    "Application Support",
    config.identifier,
    "dictation",
  );
  const manifest = readFileSync(
    new URL(
      "../app/src-tauri/dictation/Sources/SituateDictation/ModelManifest.swift",
      import.meta.url,
    ),
    "utf8",
  );
  const revision = manifest.match(/\brevision\s*=\s*"([a-f0-9]{40})"/u)?.[1];
  if (revision && existsSync(join(installed, revision))) return installed;
  return join(library, "Caches", "Situate", "Dictation");
}

export function dictationDevEnvironment(env = process.env, home = homedir()) {
  return {
    SITUATE_DICTATION_MODEL_SOURCE:
      env.SITUATE_DICTATION_MODEL_SOURCE ?? defaultModelSource(home),
  };
}
