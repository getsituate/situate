import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { delimiter, join } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

const service = new URL("../services/sync/", import.meta.url);
const smoke = fileURLToPath(new URL("docker-smoke.sh", service));

test("the sync image uses pinned bases and an allowlisted build context", () => {
  const read = (file) => readFileSync(new URL(file, service), "utf8");
  const dockerfile = read("Dockerfile");
  const bases = dockerfile.match(/^FROM .+$/gm);
  assert.equal(bases.length, 2);
  for (const base of bases)
    assert.match(base, /@sha256:[a-f0-9]{64}(?: AS [a-z]+)?$/);
  assert.match(dockerfile, /^FROM rust:1\.98\.1-/m);
  assert.match(
    dockerfile,
    /^RUN cargo build --locked --release --bin situate-sync/m,
  );
  assert.match(dockerfile, /^USER 65532:65532$/m);
  assert.doesNotMatch(dockerfile, /^VOLUME |^ENTRYPOINT .*--initialize/m);
  assert.deepEqual(read(".dockerignore").trim().split("\n"), [
    "**",
    "!Cargo.toml",
    "!Cargo.lock",
    "!src/",
    "!src/**",
  ]);
});

const fakeDocker = `#!/usr/bin/env bash
set -euo pipefail
printf '%s\\n' "$*" >> "$TRACE"
case "$1" in
  build|start|rm|image) ;;
  logs) printf '%s\\n' "$REFUSAL_LOG" >&2 ;;
  volume)
    if [[ "$2" == create ]]; then echo store; fi
    ;;
  create)
    count=0
    if [[ -f "$TMPDIR/count" ]]; then read -r count < "$TMPDIR/count"; fi
    echo "$((count + 1))" > "$TMPDIR/count"
    echo "container-$((count + 1))"
    ;;
  inspect)
    case "$3" in
      *ExitCode*) echo "$REFUSAL_EXIT:false:" ;;
      *) if [[ "$4" == container-1 ]]; then echo exited; else echo running; fi ;;
    esac
    ;;
  port) echo 127.0.0.1:43210 ;;
  *) exit 88 ;;
esac
`;

function runSmoke(
  t,
  {
    refusalExit = "1",
    refusalLog = "situate-sync: cannot open store: synchronization store is not initialized",
    readyStatus = "200",
  } = {},
) {
  const root = mkdtempSync(join(tmpdir(), "sync-smoke-test-"));
  t.after(() => rmSync(root, { force: true, recursive: true }));
  const trace = join(root, "trace");
  for (const [command, script] of [
    ["docker", fakeDocker],
    [
      "curl",
      `#!/usr/bin/env bash
url="\${@: -1}"
printf 'curl %s\\n' "$url" >> "$TRACE"
if [[ "$url" == */readyz ]]; then echo "$READY_STATUS"; else echo 200; fi
`,
    ],
    ["sleep", "#!/usr/bin/env bash\nexit 0\n"],
  ])
    writeFileSync(join(root, command), script, { mode: 0o700 });
  const result = spawnSync("bash", [smoke], {
    encoding: "utf8",
    env: {
      ...process.env,
      PATH: [root, process.env.PATH].join(delimiter),
      TRACE: trace,
      TMPDIR: root,
      REFUSAL_EXIT: refusalExit,
      REFUSAL_LOG: refusalLog,
      READY_STATUS: readyStatus,
    },
  });
  assert.ifError(result.error);
  return { ...result, trace: readFileSync(trace, "utf8") };
}

test("sync smoke uses the same mounted store for refusal, initialization, and replacement", (t) => {
  const result = runSmoke(t);
  assert.equal(result.status, 0, result.stderr);
  const starts = result.trace
    .split("\n")
    .filter((line) => line.startsWith("create "));
  assert.equal(starts.length, 3);
  for (const line of starts)
    assert.match(
      line,
      /--read-only --cap-drop=ALL --security-opt no-new-privileges --mount type=volume,source=store,target=\/var\/lib\/situate-sync/,
    );
  assert.match(starts[0], /--publish 127\.0\.0\.1::8080/);
  assert.doesNotMatch(starts[0], /--initialize/);
  assert.equal(starts[1], `${starts[0]} --initialize`);
  assert.equal(starts[2], starts[0]);
  assert.deepEqual(
    result.trace
      .match(/^curl .*\/(?:healthz|readyz)$/gm)
      .map((line) => line.split("/").at(-1)),
    ["healthz", "readyz", "healthz", "readyz"],
  );
  for (const id of [1, 2, 3])
    assert.match(result.trace, new RegExp(`^rm -f container-${id}$`, "m"));
  assert.match(result.trace, /^volume rm store$/m);
  assert.match(result.trace, /^image rm situate-sync-smoke:/m);
});

test("sync smoke fails and cleans up on unexpected startup results or failed readiness", (t) => {
  for (const [settings, message, container] of [
    [{ refusalExit: "0" }, /reject an uninitialized store/, 1],
    [{ refusalExit: "127" }, /reject an uninitialized store/, 1],
    [
      {
        refusalLog:
          "situate-sync: cannot bind listener: Address already in use",
      },
      /exited without reporting a missing store/,
      1,
    ],
    [
      {
        refusalLog:
          "situate-sync: cannot open store: storage I/O failed: Permission denied",
      },
      /exited without reporting a missing store/,
      1,
    ],
    [{ readyStatus: "503" }, /did not return HTTP 200/, 2],
  ]) {
    const result = runSmoke(t, settings);
    assert.equal(result.status, 1, result.stderr);
    assert.match(result.stderr, message);
    assert.match(
      result.trace,
      new RegExp(`^rm -f container-${container}$`, "m"),
    );
    assert.doesNotMatch(result.trace, /container-3/);
    assert.match(result.trace, /^volume rm store$/m);
    assert.match(result.trace, /^image rm situate-sync-smoke:/m);
  }
});
