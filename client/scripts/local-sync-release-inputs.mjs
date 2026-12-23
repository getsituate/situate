import { writeFile } from "node:fs/promises";
import { join } from "node:path";
import {
  releaseHistoryBytes,
  releaseHistoryDigest,
} from "./release-history.mjs";

export async function localSyncReleaseInputs(directory) {
  const version = "2026.12.42";
  const history = {
    schemaVersion: 1,
    installedVersion: version,
    releases: [
      { version, locales: { en: { title: "Test build", entries: [] } } },
    ],
  };
  const file = join(directory, "sync-test-release-history.json");
  await writeFile(file, releaseHistoryBytes(history), {
    flag: "wx",
    mode: 0o600,
  });
  return {
    SITUATE_RELEASE_VERSION: version,
    SITUATE_RELEASE_HISTORY_FILE: file,
    SITUATE_RELEASE_HISTORY_SHA256: releaseHistoryDigest(history),
    SITUATE_MIGRATION_MINIMUM_VERSIONS: '{"3":"2026.11.27"}',
  };
}

if (import.meta.main) {
  console.log(JSON.stringify(await localSyncReleaseInputs(process.argv[2])));
}
