import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { setTimeout } from "node:timers/promises";

export const RELEASE_REPOSITORY = "getsituate/situate";

export function assertReleaseRepository(repository) {
  assert.equal(repository, RELEASE_REPOSITORY, "Unexpected release repository");
}

function assertGitHubId(value) {
  assert(
    Number.isSafeInteger(value) && value > 0,
    "Expected exact positive GitHub ID",
  );
}

const networkTimeout =
  /(?:connect: (?:operation|connection) timed out|i\/o timeout|TLS handshake timeout)$/iu;

async function retryTimedOutRead(read, delay) {
  for (let attempt = 1; ; attempt++) {
    try {
      return await read();
    } catch (error) {
      const timedOut =
        error.name === "TimeoutError" ||
        error.cause?.code === "UND_ERR_CONNECT_TIMEOUT" ||
        networkTimeout.test(String(error.stderr).trimEnd());
      if (!timedOut || error.signal || attempt >= 3) throw error;
      await delay(attempt * 1000);
    }
  }
}

export function githubAdapter({
  execute = execFileSync,
  delay = setTimeout,
  environment = process.env,
} = {}) {
  const env = Object.fromEntries(
    ["PATH", "HOME", "GH_TOKEN", "GITHUB_TOKEN", "GH_CONFIG_DIR", "LANG"]
      .filter((name) => Object.hasOwn(environment, name))
      .map((name) => [name, environment[name]]),
  );
  const api = async (
    repository,
    path,
    { method = "GET", body, binary = false, paginate = false, query } = {},
  ) => {
    assertReleaseRepository(repository);
    const args = [
      "api",
      "--hostname",
      "github.com",
      ...(paginate ? ["--paginate", "--slurp"] : []),
      "--method",
      method,
      "-H",
      `Accept: ${binary ? "application/octet-stream" : "application/vnd.github+json"}`,
      path,
    ];
    if (query) args.push("-f", `query=${query}`);
    if (body !== undefined) args.push("--input", "-");
    const options = {
      env,
      input: body === undefined ? undefined : JSON.stringify(body),
      encoding: binary ? undefined : "utf8",
      maxBuffer: 1024 * 1024 * 1024,
      stdio: ["pipe", "pipe", "pipe"],
    };
    const run = () => execute("gh", args, options);
    return method === "GET" || query ? retryTimedOutRead(run, delay) : run();
  };
  const json = async (repo, path, options) =>
    JSON.parse(await api(repo, path, options));
  return {
    async getRelease(repo, id) {
      assertGitHubId(id);
      return json(repo, `repos/${repo}/releases/${id}`);
    },
    async listReleases(repo) {
      const pages = await json(repo, `repos/${repo}/releases?per_page=100`, {
        paginate: true,
      });
      return pages.flat();
    },
    async listTags(repo) {
      const pages = await json(repo, "graphql", {
        method: "POST",
        paginate: true,
        query: `query($endCursor: String) {
          repository(owner: "getsituate", name: "situate") {
            refs(refPrefix: "refs/tags/", first: 100, after: $endCursor) {
              nodes { name target { __typename oid ... on Tag { message target { __typename oid } } } }
              pageInfo { hasNextPage endCursor }
            }
          }
        }`,
      });
      const tags = new Map();
      for (const page of pages) {
        for (const { name, target } of page.data.repository.refs.nodes) {
          if (
            target.__typename !== "Tag" ||
            target.target.__typename !== "Commit"
          )
            continue;
          assert(!tags.has(name), "Duplicate reservation tag");
          tags.set(name, {
            tag: name,
            tagObject: target.oid,
            message: target.message,
            sourceRevision: target.target.oid,
          });
        }
      }
      return tags;
    },
    async getTag(repo, tag) {
      const ref = await json(
        repo,
        `repos/${repo}/git/ref/tags/${encodeURIComponent(tag)}`,
      );
      assert.equal(
        ref.object.type,
        "tag",
        "Release reservation must be annotated",
      );
      const object = await json(
        repo,
        `repos/${repo}/git/tags/${ref.object.sha}`,
      );
      assert.equal(
        object.object.type,
        "commit",
        "Reservation must point directly to a commit",
      );
      return {
        tag,
        tagObject: ref.object.sha,
        sourceRevision: object.object.sha,
        message: object.message,
      };
    },
    async downloadAsset(repo, releaseId, assetId) {
      assertGitHubId(releaseId);
      assertGitHubId(assetId);
      const release = await this.getRelease(repo, releaseId);
      assert(
        release.assets.some((asset) => asset.id === assetId),
        "Asset does not belong to release",
      );
      return api(repo, `repos/${repo}/releases/assets/${assetId}`, {
        binary: true,
      });
    },
    async createDraft(repo, body) {
      return json(repo, `repos/${repo}/releases`, { method: "POST", body });
    },
    async uploadAsset(repo, releaseId, name, bytes) {
      assertReleaseRepository(repo);
      assertGitHubId(releaseId);
      return JSON.parse(
        execute(
          "gh",
          [
            "api",
            "--hostname",
            "github.com",
            "--method",
            "POST",
            "-H",
            "Content-Type: application/octet-stream",
            "-H",
            `Content-Length: ${bytes.length}`,
            `https://uploads.github.com/repos/${repo}/releases/${releaseId}/assets?name=${encodeURIComponent(name)}`,
            "--input",
            "-",
          ],
          {
            env,
            input: bytes,
            encoding: "utf8",
            maxBuffer: 1024 * 1024,
            stdio: ["pipe", "pipe", "pipe"],
          },
        ),
      );
    },
    async finalize(repo, releaseId) {
      assertGitHubId(releaseId);
      return json(repo, `repos/${repo}/releases/${releaseId}`, {
        method: "PATCH",
        body: { draft: false, make_latest: "false" },
      });
    },
    async getRun(repo, runId) {
      assertGitHubId(runId);
      return json(repo, `repos/${repo}/actions/runs/${runId}`);
    },
    async getWorkflow(repo, workflowId) {
      assertGitHubId(workflowId);
      return json(repo, `repos/${repo}/actions/workflows/${workflowId}`);
    },
  };
}

export function githubHistoryAdapter({
  fetch = globalThis.fetch,
  ...options
} = {}) {
  const { listReleases, listTags } = githubAdapter(options);
  const metadata = new Map();
  return {
    listReleases,
    listTags,
    async downloadMetadata(repo, release, asset) {
      assertReleaseRepository(repo);
      assertGitHubId(asset.id);
      assert(
        /^v\d+\.\d+\.\d+$/.test(release.tag_name) &&
          /^[a-z-]+\.json$/.test(asset.name),
      );
      const cached = metadata.get(asset.id);
      if (cached && asset.digest === cached.digest) return cached.bytes;
      const url = `https://github.com/${repo}/releases/download/${release.tag_name}/${asset.name}`;
      const bytes = await retryTimedOutRead(async () => {
        const response = await fetch(url, {
          signal: AbortSignal.timeout(30_000),
        });
        assert(
          response.ok,
          `Could not download ${asset.name} (HTTP ${response.status})`,
        );
        return Buffer.from(await response.arrayBuffer());
      }, options.delay ?? setTimeout);
      if (asset.digest) {
        const digest = `sha256:${createHash("sha256").update(bytes).digest("hex")}`;
        assert.equal(digest, asset.digest, `Asset hash differs: ${asset.name}`);
        metadata.set(asset.id, { digest, bytes });
      }
      return bytes;
    },
  };
}

export function readOnlyGitHubAdapter(options) {
  const adapter = githubAdapter(options);
  return Object.fromEntries(
    [
      "getRelease",
      "listReleases",
      "getTag",
      "downloadAsset",
      "getRun",
      "getWorkflow",
    ].map((name) => [name, adapter[name].bind(adapter)]),
  );
}
