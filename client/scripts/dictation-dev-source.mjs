import { lstatSync, readFileSync } from "node:fs";
import { homedir } from "node:os";
import { join } from "node:path";
import config from "../app/src-tauri/tauri.conf.json" with { type: "json" };

export function readPinnedModel() {
  const manifest = readFileSync(
    new URL(
      "../app/src-tauri/dictation/Sources/SituateDictation/ModelManifest.swift",
      import.meta.url,
    ),
    "utf8",
  );
  const revision = manifest.match(/\brevision\s*=\s*"([a-f0-9]{40})"/u)?.[1];
  const entries = manifest.split(/\bModelFile\s*\(/u).slice(1);
  const files = entries.map((entry) => {
    const path = entry.match(/\bpath:\s*"([^"]+)"/u)?.[1];
    const size = entry.match(/\bsize:\s*([\d_]+)/u)?.[1];
    return { path, size: Number(size?.replaceAll("_", "")) };
  });
  return { revision, files };
}

function hasInstalledModel(root) {
  const { revision, files } = readPinnedModel();
  if (!revision || !files.length) return false;
  return files.every(({ path, size }) => {
    if (!path || !Number.isSafeInteger(size)) return false;
    try {
      const file = lstatSync(join(root, revision, path));
      return file.isFile() && file.size === size;
    } catch {
      return false;
    }
  });
}

function defaultModelSource(home) {
  const library = join(home, "Library");
  const installed = join(
    library,
    "Application Support",
    config.identifier,
    "dictation",
  );
  if (hasInstalledModel(installed)) return installed;
  return join(library, "Caches", "Situate", "Dictation");
}

export function dictationDevEnvironment(env = process.env, home = homedir()) {
  return {
    SITUATE_DICTATION_MODEL_SOURCE:
      env.SITUATE_DICTATION_MODEL_SOURCE ?? defaultModelSource(home),
  };
}
