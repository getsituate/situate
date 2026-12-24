import { writeFile } from "node:fs/promises";
import { join } from "node:path";
import {
  releaseHistoryBytes,
  releaseHistoryDigest,
} from "./release-history.mjs";

function syntheticRelease() {
  const version = "2026.12.42";
  const history = {
    schemaVersion: 1,
    installedVersion: version,
    releases: [
      { version, locales: { en: { title: "Test build", entries: [] } } },
    ],
  };
  return {
    history: releaseHistoryBytes(history),
    SITUATE_RELEASE_VERSION: version,
    SITUATE_RELEASE_HISTORY_SHA256: releaseHistoryDigest(history),
    SITUATE_MIGRATION_MINIMUM_VERSIONS: '{"3":"2026.11.27"}',
  };
}

export async function localSyncReleaseInputs(directory) {
  const { history, ...inputs } = syntheticRelease();
  const file = join(directory, "sync-test-release-history.json");
  await writeFile(file, history, { flag: "wx", mode: 0o600 });
  return { ...inputs, SITUATE_RELEASE_HISTORY_FILE: file };
}

if (import.meta.main) {
  if (process.argv.length !== 2) throw new Error("Expected no arguments.");
  console.log(JSON.stringify(syntheticRelease()));
}
