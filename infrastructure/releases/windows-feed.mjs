import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import {
  readWindowsInstaller,
  windowsArchitectures,
  windowsReleaseTag,
  windowsStableEndpoint,
} from "../../client/scripts/windows-release.mjs";

const downloadEndpoint =
  "https://getsituate.com/releases/windows/current/download.json";

export function windowsPublicationForRelease(directory, identity, publicKey) {
  const release = JSON.parse(
    readFileSync(join(directory, "windows-release.json"), "utf8"),
  );
  const { version, sourceRevision, tag, repository } = identity;
  assert.equal(repository, "getsituate/situate");
  assert.equal(tag, windowsReleaseTag(version));
  assert.equal(release.source, sourceRevision);
  assert.equal(release.version, version);
  const platforms = {};
  const installers = {};
  const artifacts = [];
  for (const [target, { updater, download }] of Object.entries(
    windowsArchitectures,
  )) {
    const { file, sha256, size, signature } = readWindowsInstaller(
      directory,
      version,
      target,
      publicKey,
    );
    artifacts.push({ target, file, size, sha256 });
    platforms[updater] = {
      url: `https://github.com/${repository}/releases/download/${tag}/${file}`,
      signature,
    };
    installers[download] = {
      url: `https://getsituate.com/releases/${version}/${file}`,
      size,
      sha256,
    };
  }
  assert.deepEqual(
    release.artifacts,
    artifacts,
    "Windows installers differ from the sealed release manifest",
  );
  return {
    artifacts,
    update: { version, distribution: "direct", platforms },
    download: { version, distribution: "direct", installers },
  };
}

function fetchPublic(fetchImpl, url, timeout) {
  return fetchImpl(url, {
    redirect: "error",
    cache: "no-store",
    credentials: "omit",
    signal: AbortSignal.timeout(timeout),
  });
}

async function verifyPublicMetadata(fetchImpl, url, expected, label) {
  const response = await fetchPublic(fetchImpl, url, 30_000);
  assert(response.ok, `The public Windows ${label} is unavailable.`);
  assert(
    response.headers
      .get("cache-control")
      ?.split(",")
      .some((item) => item.trim().toLowerCase() === "no-store"),
    `The public Windows ${label} must not be cached.`,
  );
  const chunks = [];
  let bytes = 0;
  for await (const chunk of response.body) {
    bytes += chunk.length;
    assert(
      bytes <= 1024 * 1024,
      "The public Windows update feed exceeds 1 MiB.",
    );
    chunks.push(chunk);
  }
  assert.deepEqual(
    JSON.parse(Buffer.concat(chunks)),
    expected,
    `The public Windows ${label} differs from the activated release.`,
  );
}

export function verifyPublicWindowsFeed(expected, { fetchImpl = fetch } = {}) {
  return verifyPublicMetadata(
    fetchImpl,
    windowsStableEndpoint,
    expected,
    "update feed",
  );
}

export async function verifyPublicWindowsDownloads(
  expected,
  { fetchImpl = fetch } = {},
) {
  const verifyDescriptor = () =>
    verifyPublicMetadata(
      fetchImpl,
      downloadEndpoint,
      expected,
      "download descriptor",
    );
  await verifyDescriptor();
  for (const installer of Object.values(expected.installers)) {
    const response = await fetchPublic(fetchImpl, installer.url, 120_000);
    assert(response.ok, "A public Windows installer is unavailable.");
    const digest = createHash("sha256");
    let size = 0;
    for await (const chunk of response.body) {
      size += chunk.length;
      assert(
        size <= installer.size,
        "Public Windows installer size differs from the candidate.",
      );
      digest.update(chunk);
    }
    assert(
      size === installer.size && digest.digest("hex") === installer.sha256,
      "Public Windows installer bytes differ from the candidate.",
    );
  }
  await verifyDescriptor();
}
