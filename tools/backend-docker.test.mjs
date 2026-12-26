import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import { createHash, X509Certificate } from "node:crypto";
import { once } from "node:events";
import {
  existsSync,
  mkdtempSync,
  readFileSync,
  realpathSync,
  rmSync,
  statSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { delimiter, dirname, join } from "node:path";
import test from "node:test";
import { setTimeout as delay } from "node:timers/promises";
import { fileURLToPath } from "node:url";

const service = new URL("../services/backend/", import.meta.url);
const smoke = fileURLToPath(new URL("docker-smoke.sh", service));
const supervisor = fileURLToPath(new URL("local-stack.sh", service));

const read = (file) => readFileSync(new URL(file, service), "utf8");

test("the backend image uses pinned bases and an allowlisted build context", () => {
  const dockerfile = read("Dockerfile");
  assert.match(dockerfile, /^FROM scratch AS admin$/m);
  const bases = dockerfile.match(/^FROM (?!scratch ).+$/gm);
  assert.match(
    dockerfile,
    /^COPY --from=admin \/index\.html \/usr\/share\/situate-admin\/index\.html$/m,
  );
  assert.match(
    dockerfile,
    /^COPY --from=admin \/assets\/\* \/usr\/share\/situate-admin\/assets\/$/m,
  );
  assert.equal(bases.length, 2);
  for (const base of bases)
    assert.match(base, /@sha256:[a-f0-9]{64}(?: AS [a-z]+)?$/);
  assert.match(dockerfile, /^FROM rust:1\.98\.1-/m);
  assert.match(
    dockerfile,
    /^RUN cargo build --locked --release --bin situate-backend/m,
  );
  assert.match(dockerfile, /^USER 65532:65532$/m);
  assert.match(dockerfile, /^CMD \["--listen", "0.0.0.0:8080"\]$/m);
  assert.doesNotMatch(dockerfile, /^VOLUME |--initialize|--data-dir/m);
  assert.deepEqual(read(".dockerignore").trim().split("\n"), [
    "**",
    "!Cargo.toml",
    "!Cargo.lock",
    "!LICENSE",
    "!image-notices.sh",
    "!src/",
    "!src/**",
    "!sync-protocol/",
    "!sync-protocol/Cargo.toml",
    "!sync-protocol/src/",
    "!sync-protocol/src/**",
  ]);
});

test("the backend image carries the project and dependency notices", () => {
  assert.equal(read("LICENSE"), read("../../LICENSE"));
  const dockerfile = read("Dockerfile");
  assert.match(
    dockerfile,
    /^COPY LICENSE image-notices\.sh \.\/\nRUN bash image-notices\.sh$/m,
  );
  assert.match(
    dockerfile,
    /^COPY --from=build \/build\/notices\/ \/usr\/share\/doc\/situate-backend\/$/m,
  );
});

test("Compose runs the read-only backend with one retained store and only loopback HTTP ports", () => {
  const compose = read("compose.yaml");
  assert.match(compose, /^ {4}read_only: true$/m);
  const password = "${SYNC_STACK_DB_PASSWORD:?Start with local-stack.sh}";
  assert.ok(compose.includes(`POSTGRES_PASSWORD: ${password}`));
  assert.ok(
    compose.includes(`postgres://situate:${password}@postgres:5432/situate`),
  );
  assert.match(
    compose,
    /^ {4}command: "--listen 0\.0\.0\.0:8080 \$\{SYNC_STACK_INITIALIZE:-\}"$/m,
  );
  assert.match(
    compose,
    /^ {4}volumes: \[pgdata:\/var\/lib\/postgresql\/data\]$/m,
  );
  assert.deepEqual(
    compose.match(/^\s+ports: .+$/gm).map((line) => line.trim()),
    ['ports: ["127.0.0.1::8080"]', 'ports: ["127.0.0.1::8025"]'],
  );
  assert.deepEqual(
    compose.match(/^ {2}(?:postgres|mailpit):\n {4}image: .+$/gm).length,
    2,
  );
  assert.match(compose, /postgres:17-alpine@sha256:[0-9a-f]{64}$/m);
  assert.match(compose, /axllent\/mailpit:v[\d.]+@sha256:[0-9a-f]{64}$/m);
  assert.doesNotMatch(compose, /env_file:|--data-dir|SMTP_PASSWORD/);
  assert.equal(compose.match(/\*no-client-proxy/g).length, 3);
  for (const name of [
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "FTP_PROXY",
    "NO_PROXY",
    "ALL_PROXY",
  ]) {
    assert.ok(compose.includes(`  ${name}: ""`));
    assert.ok(compose.includes(`  ${name.toLowerCase()}: ""`));
  }
});

const fakeDocker = `#!/usr/bin/env bash
set -euo pipefail
printf '%s\n' "$*" >> "$TRACE"
[[ "$DOCKER_CONFIG" == "$TMPDIR/docker-config" && -z "\${SITUATE_SYNC_CODE_KEY:-}" ]]
if [[ "$1" == context ]]; then
  if [[ "$2" == show ]]; then echo desktop; else echo "$ENDPOINT"; fi
  exit
fi
[[ "$1 $2" == '--host unix:///test/docker.sock' ]]
shift 2
if [[ "$1" != compose || "$2" == version ]]; then
  [[ -z "\${SYNC_STACK_CODE_KEY:-}" && -z "\${SYNC_STACK_DB_PASSWORD:-}" ]]
fi
case "$1" in
  version) echo "$ENGINE_VERSION" ;;
  build)
    [[ "$*" == *" --build-context admin=$STACK_WORK/admin "* ]]
    [[ -f "$STACK_WORK/admin/assets/index.js" && -f "$STACK_WORK/admin/index.html" ]]
    for proxy in HTTP_PROXY HTTPS_PROXY FTP_PROXY NO_PROXY ALL_PROXY; do
      lower="$(printf '%s' "$proxy" | tr '[:upper:]' '[:lower:]')"
      [[ "$*" == *"--build-arg $proxy= "* && "$*" == *"--build-arg $lower= "* ]]
    done
    if [[ "\${FAIL_BUILD:-}" == yes ]]; then exit 90; fi
    printf '%s\\n' "\${@: -2:1}" > "$TMPDIR/build"
    if [[ "$WAIT_IN_BUILD" == yes ]]; then sleep 20; fi ;;
  ps)
    if [[ "$*" == *'{{.State}}'* ]]; then
      [[ "$*" == *"com.docker.compose.project=$PROJECT"* &&
         "$*" == *"org.getsituate.sync.run=$SYNC_STACK_RUN"* &&
         "$*" == *'--all'* && "$*" == *'com.docker.compose.service'* ]]
      mode=running
      if [[ -f "$TMPDIR/probe" ]]; then mode="$(<"$TMPDIR/probe")"; fi
      echo "probe=$mode" >> "$TRACE"
      case "$mode" in
        timeout) sleep 20 ;;
        failed) printf '%s\\n' 'backend exited' 'postgres running' 'mailpit running'; exit 92 ;;
        partial) echo 'postgres exited'; exit 0 ;;
      esac
      printf '%s\\n' 'postgres running' "mailpit $mode" 'backend running'
    elif [[ -f "$TMPDIR/stale" ]]; then
      if [[ "$*" == *"--filter volume="* ]]; then
        echo "$POSTGRES_ID"
        if [[ "$FOREIGN" == attached-volume ]]; then echo foreign-container; fi
      elif [[ "$*" == *"--filter network="* && "$FOREIGN" == attached-network ]]; then
        echo foreign-container
      else
        printf '%s\\n' "$SYNC_ID" "$POSTGRES_ID" "$MAIL_ID"
      fi
    elif [[ "$*" == *com.docker.compose.service=postgres* ]]; then
      [[ "$*" == *"com.docker.compose.project=$(<"$TMPDIR/project")"* &&
         "$*" == *"org.getsituate.sync.run=$SYNC_STACK_RUN"* &&
         "$*" == *"volume=$(<"$TMPDIR/project")_pgdata"* ]]
      printf '%s\\n' "$POSTGRES_ID"
    elif [[ "$*" == *com.docker.compose.service=backend* ]]; then
      [[ "$*" == *"com.docker.compose.project=$(<"$TMPDIR/project")"* &&
         "$*" == *"org.getsituate.sync.run=$SYNC_STACK_RUN"* ]]
      printf '%s\\n' "$SYNC_ID"
    elif [[ "$*" == *org.getsituate.sync.run=* ]]; then
      if [[ -f "$TMPDIR/up" ]]; then printf '%s\n' owned-1 owned-2 owned-3; fi
    elif [[ "$*" == *"--filter volume="* ]]; then
      if [[ "$FOREIGN" == attached-volume || ( "$FOREIGN" == late-attachment && -f "$TMPDIR/build" ) ]]; then echo foreign-container; fi
    elif [[ "$FOREIGN" == container || -f "$TMPDIR/containers" ]]; then echo foreign-container; fi ;;
  container)
    [[ "$2" == inspect && "$3" == --format ]]
    state=exited
    run="$OLD_RUN"
    directory="$STACK_DIR"
    mount=volumes:
    case "\${@: -1}" in
      "$SYNC_ID") service=backend ;;
      "$POSTGRES_ID")
        service=postgres
        mount="volumes:\${PROJECT}_pgdata:/var/lib/postgresql/data"
        if [[ "$FOREIGN" == mount ]]; then mount=volumes:other; fi ;;
      "$MAIL_ID")
        service=mailpit
        case "$FOREIGN" in
          active) state=running ;;
          restarting) state=restarting ;;
          no-run) run= ;;
          inspect) exit 91 ;;
          other-run) run=ffffffffffffffffffffffffffffffff ;;
          other-tree) directory=/other ;;
          unknown-service) service=other ;;
        esac ;;
      *) exit 88 ;;
    esac
    echo "$run $service $state /$PROJECT-$service-1 \${PROJECT}_default $mount $directory" ;;
  network)
    if [[ "$2" == ls && -f "$TMPDIR/stale-net" ]]; then
      echo "$NETWORK_ID"
    elif [[ "$2" == inspect ]]; then
      [[ "\${@: -1}" == "$NETWORK_ID" ]]
      run="$OLD_RUN"
      if [[ "$FOREIGN" == network ]]; then run=other; fi
      endpoints=0
      if [[ "$FOREIGN" == endpoint ]]; then endpoints=1; fi
      echo "\${PROJECT}_default $PROJECT default $run $endpoints"
    elif [[ "$2" == rm && "$3" == "$NETWORK_ID" ]]; then
      rm "$TMPDIR/stale-net"
    elif [[ "$2" == ls && "$*" == *org.getsituate.sync.run=* && -f "$TMPDIR/up" ]]; then
      if [[ "$CLEANUP" == hang ]]; then sleep 20; fi
      echo owned-net
    elif [[ "$2" == ls && ( "$FOREIGN" == network || -f "$TMPDIR/network" ) ]]; then
      echo existing-net
    elif [[ "$2" == rm ]]; then
      if [[ "$CLEANUP" == fail ]]; then exit 90; fi
      rm -f "$TMPDIR/network"
    fi ;;
  volume)
    if [[ "$2" == ls ]]; then
      if [[ "$FOREIGN" == volume || ( "$FOREIGN" == late-owner && -f "$TMPDIR/build" ) ]]; then echo another-project/foreign; exit; fi
      if [[ "$MODEL_STORE" == yes ]]; then
        [[ "$*" == *"name=^\${PROJECT}_pgdata$"* ]]
        if [[ -f "$TMPDIR/\${PROJECT}_pgdata" ]]; then
          head -n 1 "$TMPDIR/\${PROJECT}_pgdata"
        fi
      elif [[ -f "$TMPDIR/up" ]]; then
        if [[ "$CLEANUP" == foreign-volume ]]; then
          echo "$(<"$TMPDIR/project")/not-this-run"
        else
          echo "$(<"$TMPDIR/project")/$SYNC_STACK_VOLUME_OWNER"
        fi
      fi
    elif [[ "$2" == rm && "$MODEL_STORE" == yes ]]; then
      if [[ "\${FAIL_REMOVE:-}" == yes ]]; then exit 91; fi
      rm -- "$TMPDIR/$3"
    fi ;;
  image)
    if [[ "$2" == inspect && "$3" == --format ]]; then echo "$IMAGE_ID"
    elif [[ "$2" == ls && -f "$TMPDIR/build" ]]; then echo "$IMAGE_ID"; fi ;;
  compose)
    if [[ "$2" == version ]]; then exit; fi
    [[ "$2 $3" == '--env-file /dev/null' && -z "\${COMPOSE_FILE:-}" && -z "\${COMPOSE_PROJECT_NAME:-}" ]]
    shift 7
    [[ "$1" == --project-name ]]
    echo "$2" > "$TMPDIR/project"
    shift 2
    [[ "$SYNC_STACK_CODE_KEY" =~ ^[0-9a-f]{64}$ && "$SYNC_STACK_CODE_KEY" != "$AMBIENT_KEY" ]]
    [[ "$SYNC_STACK_DB_PASSWORD" =~ ^[0-9a-f]{64}$ && "$SYNC_STACK_DB_PASSWORD" != "$AMBIENT_KEY" &&
       "$SYNC_STACK_DB_PASSWORD" != "$SYNC_STACK_CODE_KEY" && "$*" != *"$SYNC_STACK_DB_PASSWORD"* ]]
    [[ -z "\${SITUATE_SYNC_LOCAL_SMTP_FILE:-}" ]]
    if [[ "$1" == --file ]]; then
      [[ "$2" == */compose.smtp.yaml && "$SYNC_STACK_SMTP_FILE" == "$(cd "$TMPDIR" && pwd -P)"/situate-sync.*/smtp.json ]]
      [[ -f "$SYNC_STACK_SMTP_FILE" ]]
      shift 2
    fi
    if [[ -n "\${SITUATE_SYNC_LOCAL_ADMIN_TOKEN:-}" ]]; then
      [[ "$1" == up && "\${@: -1}" == backend && "$SITUATE_SYNC_LOCAL_ADMIN_TOKEN" =~ ^[0-9a-f]{64}$ ]]
      [[ "$SITUATE_SYNC_LOCAL_ADMIN_TOKEN" != "$SYNC_STACK_CODE_KEY" && "$SITUATE_SYNC_LOCAL_ADMIN_TOKEN" != "$SYNC_STACK_DB_PASSWORD" ]]
      printf '%s' "$SITUATE_SYNC_LOCAL_ADMIN_TOKEN" > "$TMPDIR/portal-token"
    fi
    case "$1" in
      up)
        if [[ "$MODEL_STORE" == yes ]]; then [[ "$SYNC_STACK_IMAGE" == "$(<"$TMPDIR/build")" ]]; fi
        touch "$TMPDIR/up"
        printf 'initialize=%s\n' "$SYNC_STACK_INITIALIZE" >> "$TRACE"
        if [[ "$MODEL_STORE" == yes ]]; then
          [[ "$(<"$TMPDIR/project")" == "$PROJECT" ]]
          if [[ "$*" == *" postgres mailpit" ]]; then
            touch "$TMPDIR/containers" "$TMPDIR/network"
            [[ -f "$TMPDIR/\${PROJECT}_pgdata" ]] ||
              printf '%s/%s\\n' "$PROJECT" "$SYNC_STACK_VOLUME_OWNER" > "$TMPDIR/\${PROJECT}_pgdata"
          elif [[ "$SYNC_STACK_INITIALIZE" == --initialize ]]; then
            printf '%s\\n' "$STORE_NAMESPACE" >> "$TMPDIR/\${PROJECT}_pgdata"
          fi
        fi ;;
      exec)
        if [[ "\${@: -1}" == '\\password situate' ]]; then
          [[ "$*" == "exec -T postgres psql -X -U situate -d situate -v ON_ERROR_STOP=1 -c "* ]]
          read -r first
          read -r second
          [[ "$first" == "$SYNC_STACK_DB_PASSWORD" && "$second" == "$first" ]]
          echo rotated >> "$TRACE"
        elif [[ "$MODEL_STORE" != yes ]]; then echo "$INITIALIZED"
        elif [[ "$(wc -l < "$TMPDIR/\${PROJECT}_pgdata")" -ge 2 ]]; then echo t
        else echo f; fi ;;
      port) if [[ "$2" == backend ]]; then echo "$API_ADDRESS"; else echo 127.0.0.1:43211; fi ;;
      ps)
        case "$2" in
          --all) echo 123456789abc ;;
          --quiet) [[ "$3" == postgres ]]; echo "$POSTGRES_ID" ;;
          *) if [[ "\${INCOMPATIBLE:-}" != yes ]]; then echo backend; fi; printf '%s\n' postgres mailpit ;;
        esac ;;
      logs) echo '{"event":"store_open_failed","reason":"store_incompatible"}' ;;
      *) exit 88 ;;
    esac ;;
  exec)
    [[ "$2" == "$POSTGRES_ID" && "$*" == *"psql -X -U situate -d situate"* ]]
    [[ "$*" == *"FROM public.service_state WHERE id = 1"* ]]
    [[ "$STORE_NAMESPACE" != unavailable ]] || exit 1
    if [[ "$MODEL_STORE" == yes ]]; then
      awk 'NR == 2' "$TMPDIR/\${PROJECT}_pgdata"
    else
      printf '%s\\n' "$STORE_NAMESPACE"
    fi ;;
  inspect) echo 'exited:1:false:' ;;
  logs)
    if [[ "$2" == --follow ]]; then
      [[ $# -eq 3 && "$3" == "$SYNC_ID" && "$SITUATE_BACKEND_LOG_LEVEL" == debug ]]
      trap 'touch "$TMPDIR/follower-stopped"; exit 0' TERM
      while [[ ! -f "$TMPDIR/emit-log" ]]; do sleep 0.05; done
      echo '{"level":"DEBUG","event":"probe_completed"}'
      while :; do sleep 0.05; done
    fi
    echo 'situate-backend: cannot open store: synchronization store is not initialized' ;;
  stop) ;;
  rm)
    if [[ -f "$TMPDIR/stale" ]]; then
      [[ "$*" == "rm $SYNC_ID $POSTGRES_ID $MAIL_ID" ]]
      if [[ "$CLEANUP" == fail ]]; then exit 90; fi
      rm "$TMPDIR/stale"
    else rm -f "$TMPDIR/containers"; fi ;;
  *) exit 88 ;;
esac
`;

function fixture(t, options = {}) {
  const root = mkdtempSync(join(tmpdir(), "sync-stack-test-"));
  t.after(() => rmSync(root, { force: true, recursive: true }));
  const trace = join(root, "trace");
  const ready = join(root, "ready");
  const image = `sha256:${"a".repeat(64)}`;
  const project = `sync-${root.split("-").at(-1).toLowerCase()}`;
  for (const [command, script] of [
    ["docker", fakeDocker],
    [
      "node",
      `#!/usr/bin/env bash
set -eu
[[ "$1" == */tools/run-coordinated.mjs && "$2 $3" == "-- npm" ]]
echo coordinated >> "$TMPDIR/frontend"
shift 2
exec "$@"
`,
    ],
    [
      "npm",
      `#!/usr/bin/env bash
set -eu
[[ "$1" == --prefix && "$2" == */client && "\${*:3:6}" == "run build --workspace @situate/admin -- --outDir" ]]
[[ "\${9}" == "$STACK_WORK/admin" ]]
echo npm >> "$TMPDIR/frontend"
mkdir "$STACK_WORK/admin/assets"
touch "$STACK_WORK/admin/index.html" "$STACK_WORK/admin/assets/"{index.js,licenses.txt}
case "\${BAD_ADMIN:-}" in
  fail) exit 77 ;;
  map|woff|jpg|jpeg) touch "$STACK_WORK/admin/assets/file.$BAD_ADMIN" ;;
  link) ln -s ../index.html "$STACK_WORK/admin/assets/icon.svg" ;;
  extra) touch "$STACK_WORK/admin/.env" ;;
esac
`,
    ],
    [
      "curl",
      `#!/usr/bin/env bash
url="\${@: -1}"
printf 'curl %s\\n' "$url" >> "$TRACE"
if [[ "$url" == https://* ]]; then
  while (( $# )) && [[ "$1" != --cacert ]]; do shift; done
  [[ $# -ge 2 && -f "$2" ]] || exit 90
  printf 'curl trusted authority\\n' >> "$TRACE"
fi
if [[ "$url" == *:43211/readyz && ! -e "$TMPDIR/mail-ready" ]]; then echo 503; else echo 200; fi
`,
    ],
    ["jq", "#!/usr/bin/env bash\nexit 89\n"],
  ])
    writeFileSync(join(root, command), script, { mode: 0o700 });
  return {
    root,
    trace,
    ready,
    image,
    project,
    args: ["--project", project, "--ready-file", ready],
    env: {
      ...process.env,
      PATH: [root, process.env.PATH].join(delimiter),
      TRACE: trace,
      TMPDIR: root,
      DOCKER_CONTEXT: "desktop",
      DOCKER_CONFIG: join(root, "docker-config"),
      DOCKER_HOST: "",
      ENGINE_VERSION: "28.0.0",
      WAIT_IN_BUILD: "no",
      ENDPOINT: "unix:///test/docker.sock",
      API_ADDRESS: "127.0.0.1:43210",
      COMPOSE_FILE: "foreign.yml",
      COMPOSE_PROJECT_NAME: "foreign",
      AMBIENT_KEY: "b".repeat(64),
      SYNC_STACK_CODE_KEY: "b".repeat(64),
      SYNC_STACK_DB_PASSWORD: "b".repeat(64),
      SITUATE_SYNC_CODE_KEY: "c".repeat(64),
      SITUATE_SYNC_LOCAL_SMTP_FILE: "",
      IMAGE_ID: image,
      FOREIGN: "",
      INITIALIZED: "f",
      MODEL_STORE: "no",
      PROJECT: project,
      POSTGRES_ID: "a1".repeat(32),
      SYNC_ID: "a2".repeat(32),
      MAIL_ID: "a3".repeat(32),
      NETWORK_ID: "a4".repeat(32),
      OLD_RUN: "b5".repeat(16),
      STACK_DIR: realpathSync(service),
      STORE_NAMESPACE: "ab".repeat(32),
      CLEANUP: "",
      ...options,
    },
  };
}

function run(file, args, env) {
  const result = spawnSync("bash", [file, ...args], {
    encoding: "utf8",
    env,
    timeout: 5000,
  });
  assert.ifError(result.error);
  return result;
}

async function until(predicate) {
  for (let attempt = 0; attempt < 160; attempt++) {
    if (predicate()) return;
    await delay(25);
  }
  assert.fail("Timed out waiting for the synchronization supervisor");
}

for (const collision of [false, true]) {
  test(`supervisor ${collision ? "preserves a file created during startup" : "publishes the ready origins, CA, and store namespace and handles TERM"}`, async (t) => {
    const { args, env, root, ready, trace } = fixture(t, {
      INITIALIZED: collision ? "t" : "f",
      SYNC_STACK_INITIALIZE: "ambient",
    });
    const child = spawn("bash", [supervisor, ...args], {
      env,
      stdio: "ignore",
    });
    const close = once(child, "close");
    t.after(() => child.kill("SIGTERM"));
    const commands = () =>
      existsSync(trace) ? readFileSync(trace, "utf8") : "";
    await until(() =>
      commands().includes("curl http://127.0.0.1:43211/readyz"),
    );
    assert.equal(existsSync(ready), false);
    assert.doesNotMatch(commands(), /FROM public\.service_state/);
    if (collision) writeFileSync(ready, "existing\n");
    writeFileSync(join(root, "mail-ready"), "");
    if (collision) {
      assert.deepEqual(await close, [1, null]);
      assert.equal(readFileSync(ready, "utf8"), "existing\n");
    } else {
      await until(() => existsSync(ready));
      assert.equal(statSync(ready).mode & 0o777, 0o600);
      const receipt = readFileSync(ready, "utf8").split("\n");
      assert.deepEqual(receipt.slice(0, 2), [
        "https://127.0.0.1:43210",
        "http://127.0.0.1:43211",
      ]);
      assert.equal(receipt.length, 5);
      assert.equal(receipt[3], env.STORE_NAMESPACE);
      assert.equal(receipt[4], "");
      const der = Buffer.from(receipt[2], "base64");
      assert.equal(der.toString("base64"), receipt[2]);
      const ca = new X509Certificate(der);
      assert.equal(ca.ca, true);
      assert.equal(ca.verify(ca.publicKey), true);
      assert.match(commands(), /^curl trusted authority$/m);
      child.kill("SIGTERM");
      assert.deepEqual(await close, [0, null]);
    }
    assert.doesNotMatch(commands(), /initialize=ambient/);
    if (collision) assert.doesNotMatch(commands(), /initialize=--initialize/);
    else assert.match(commands(), /initialize=--initialize/);
    assert.match(commands(), /stop --time 1 owned-1 owned-2 owned-3/);
    assert.match(commands(), /rm -f owned-1 owned-2 owned-3/);
    assert.match(commands(), /network rm owned-net/);
    assert.doesNotMatch(commands(), /volume rm|--volumes|--migrate-/);
  });
}

test("the portal gets a private per-run Mailpit target, never a relay or an inherited token", async (t) => {
  const { args, env, root, ready, trace } = fixture(t);
  const target = join(root, "admin");
  env.SITUATE_DEV_ADMIN_TARGET = target;
  env.SITUATE_SYNC_LOCAL_ADMIN_TOKEN = "ambient";
  const refused = run(supervisor, args, {
    ...env,
    SITUATE_SYNC_LOCAL_SMTP_FILE: join(root, "smtp.json"),
  });
  assert.notEqual(refused.status, 0);
  assert.match(refused.stderr, /requires Mailpit/);
  assert.equal(existsSync(target), false);

  writeFileSync(join(root, "mail-ready"), "");
  const child = spawn("bash", [supervisor, ...args], { env, stdio: "ignore" });
  t.after(() => child.kill("SIGTERM"));
  const close = once(child, "close");
  await until(() => existsSync(ready));
  const receipt = readFileSync(ready, "utf8").split("\n");
  const token = readFileSync(join(root, "portal-token"), "utf8");
  assert.match(token, /^[a-f0-9]{64}$/);
  assert.equal(statSync(target).mode & 0o777, 0o600);
  assert.deepEqual(readFileSync(target, "utf8").split("\n"), [
    ...receipt.slice(0, 3),
    token,
    "",
  ]);
  assert.ok(!receipt.includes(token));
  assert.ok(!readFileSync(trace, "utf8").includes(token));
  child.kill("SIGTERM");
  assert.deepEqual(await close, [0, null]);
});

test("every launch builds the checkout and only a reset replaces the retained worktree store", async (t) => {
  const { env, root, trace, project, ready } = fixture(t, {
    MODEL_STORE: "yes",
  });
  const volume = join(root, `${project}_pgdata`);
  const legacyPath = join(dirname(realpathSync(service)), "sync");
  const legacyOwner = createHash("sha256").update(legacyPath).digest("hex");
  const stored = `${project}/${legacyOwner}\n${env.STORE_NAMESPACE}\n`;
  writeFileSync(volume, stored);
  const restartReady = join(root, "restart-ready");
  const args = (receipt) => ["--project", project, "--ready-file", receipt];
  writeFileSync(join(root, "mail-ready"), "");

  async function launch(
    receipt,
    launchEnv,
    whileReady,
    launchArgs = args(receipt),
  ) {
    const child = spawn("bash", [supervisor, ...launchArgs], {
      env: launchEnv,
      stdio: "ignore",
    });
    const close = once(child, "close");
    try {
      await until(() => existsSync(receipt) || child.exitCode !== null);
      assert.equal(existsSync(receipt), true);
      whileReady?.();
      return readFileSync(receipt, "utf8").split("\n");
    } finally {
      child.kill("SIGTERM");
      assert.deepEqual(await close, [0, null]);
    }
  }

  const original = await launch(ready, env, () => {
    const blocked = run(
      supervisor,
      ["--reset-database", ...args(restartReady)],
      env,
    );
    assert.equal(blocked.status, 1);
    assert.match(
      blocked.stderr,
      /Cannot acquire the synchronization project lock/,
    );
    assert.equal(existsSync(restartReady), false);
  });
  assert.equal(readFileSync(volume, "utf8"), stored);
  assert.equal(original[3], env.STORE_NAMESPACE);

  const restarted = await launch(restartReady, {
    ...env,
    API_ADDRESS: "127.0.0.1:43212",
    STORE_NAMESPACE: "ef".repeat(32),
    IMAGE_ID: `sha256:${"ab".repeat(32)}`,
  });
  assert.equal(restarted[0], "https://127.0.0.1:43212");
  assert.notEqual(restarted[2], original[2]);
  assert.equal(restarted[3], original[3]);
  assert.equal(readFileSync(volume, "utf8"), stored);
  assert.equal(existsSync(join(root, "containers")), false);
  assert.equal(existsSync(join(root, "network")), false);

  const commands = readFileSync(trace, "utf8");
  assert.equal(commands.match(/^rotated$/gm)?.length, 2);
  assert.doesNotMatch(commands, /^initialize=--initialize$/m);
  assert.equal(commands.match(/ build /g)?.length, 2);
  assert.doesNotMatch(commands, /situate-backend-dev:| image tag /);
  assert.equal(commands.match(/rm -f owned-1 owned-2 owned-3/g)?.length, 2);
  assert.equal(commands.match(/network rm owned-net/g)?.length, 2);
  assert.doesNotMatch(commands, /volume rm|--volumes/);

  writeFileSync(trace, "");
  const freshReady = join(root, "fresh-ready");
  const fresh = await launch(
    freshReady,
    { ...env, STORE_NAMESPACE: "fe".repeat(32) },
    undefined,
    ["--reset-database", ...args(freshReady)],
  );
  assert.equal(fresh[3], "fe".repeat(32));
  const saved = `${project}/${legacyOwner}\n${fresh[3]}\n`;
  assert.equal(readFileSync(volume, "utf8"), saved);
  const reopened = await launch(join(root, "reopen"), env);
  assert.equal(reopened[3], fresh[3]);
  assert.equal(readFileSync(volume, "utf8"), saved);
  const resets = readFileSync(trace, "utf8");
  assert.equal(resets.match(/ build /g)?.length, 2);
  assert.equal(resets.match(/volume rm /g)?.length, 1);
  assert.ok(
    resets.indexOf(" build ") < resets.indexOf(`volume rm ${project}_pgdata`),
  );
  assert.equal(resets.match(/^initialize=--initialize$/gm)?.length, 1);
});

test("the admin build reuses only the current worktree's queue", (t) => {
  const { root, env } = fixture(t);
  const checkout = realpathSync(fileURLToPath(new URL("../../", service)));
  for (const owner of [checkout, "", root]) {
    const work = mkdtempSync(join(realpathSync(root), "situate-sync."));
    const result = spawnSync(
      "python3",
      [fileURLToPath(new URL("docker-command.py", service)), "0", "admin"],
      {
        env: { ...env, STACK_WORK: work, SITUATE_COORDINATED_WORKTREE: owner },
        encoding: "utf8",
        timeout: 5000,
      },
    );
    assert.equal(result.status, 0, result.stderr);
    const trace = join(root, "frontend");
    assert.equal(
      readFileSync(trace, "utf8"),
      owner === checkout ? "npm\n" : "coordinated\nnpm\n",
    );
    rmSync(trace);
  }
});

test("failed or unsafe admin output never reaches Docker or replaces the store", (t) => {
  const { args, env, trace } = fixture(t);
  for (const mode of ["fail", "map", "woff", "jpg", "jpeg", "link", "extra"]) {
    const result = run(supervisor, args, { ...env, BAD_ADMIN: mode });
    assert.equal(result.status, mode === "fail" ? 77 : 1);
    if (mode !== "fail")
      assert.match(result.stderr, /admin (?:asset|build output)/);
    assert.match(readFileSync(trace, "utf8"), / version /);
    assert.doesNotMatch(readFileSync(trace, "utf8"), / build |volume rm | up /);
  }
});

test("failed builds, unsafe volumes and failed removal never start a replacement", (t) => {
  const { args, env, root, trace, project, ready } = fixture(t, {
    MODEL_STORE: "yes",
  });
  const volume = join(root, `${project}_pgdata`);
  const owner = createHash("sha256")
    .update(join(dirname(realpathSync(service)), "sync"))
    .digest("hex");
  const stored = `${project}/${owner}\n${env.STORE_NAMESPACE}\n`;
  writeFileSync(volume, stored);
  for (const [flags, options] of [
    [[], { FAIL_BUILD: "yes" }],
    [["--reset-database"], { FAIL_BUILD: "yes" }],
    [[], { FOREIGN: "attached-volume" }],
    [["--reset-database"], { FOREIGN: "attached-volume" }],
    [[], { FOREIGN: "late-owner" }],
    [[], { FOREIGN: "late-attachment" }],
    [["--reset-database"], { FOREIGN: "late-owner" }],
    [["--reset-database"], { FOREIGN: "late-attachment" }],
    [["--reset-database"], { FAIL_REMOVE: "yes" }],
  ]) {
    writeFileSync(trace, "");
    rmSync(join(root, "build"), { force: true });
    const result = run(supervisor, [...flags, ...args], { ...env, ...options });
    assert.notEqual(result.status, 0);
    const commands = readFileSync(trace, "utf8");
    if (options.FOREIGN === "attached-volume") {
      assert.match(result.stderr, /volume is already attached/);
      assert.doesNotMatch(commands, / build /);
    }
    if (options.FOREIGN?.startsWith("late-") || options.FAIL_BUILD)
      assert.match(commands, / build /);
    if (options.FAIL_REMOVE) assert.match(commands, /volume rm /);
    else assert.doesNotMatch(commands, /volume rm /);
    assert.doesNotMatch(commands, / up |--volumes/);
    assert.equal(existsSync(ready), false);
    assert.equal(readFileSync(volume, "utf8"), stored);
  }
});

test("the supervisor rejects obsolete upgrade flags and conflicting storage options before starting Docker", (t) => {
  const { args, env, trace } = fixture(t);
  for (const flags of [
    ["--reset-database", "--disposable", ...args],
    ["--migrate-v15-to-v16", ...args],
  ]) {
    const result = run(supervisor, flags, env);
    assert.match(result.stderr, /Usage:/);
    assert.equal(existsSync(trace), false);
  }
});

test("a retained incompatible database stops startup without migration or reset", (t) => {
  const { args, env, trace, ready } = fixture(t, {
    INITIALIZED: "t",
    INCOMPATIBLE: "yes",
  });
  const result = run(supervisor, args, env);
  assert.equal(result.status, 1);
  assert.match(result.stderr, /incompatible.*database/i);
  assert.equal(existsSync(ready), false);
  assert.doesNotMatch(
    readFileSync(trace, "utf8"),
    /volume rm|--initialize|--migrate-/,
  );
});

test("the supervisor retries uncertain Docker checks and stops only on a confirmed exit", async (t) => {
  const { args, env, root, ready, trace } = fixture(t);
  const probe = (mode) => writeFileSync(join(root, "probe"), mode);
  const commands = () => readFileSync(trace, "utf8");
  writeFileSync(join(root, "mail-ready"), "");
  probe("timeout");
  const child = spawn("bash", [supervisor, ...args], { env });
  const close = once(child, "close");
  t.after(() => child.kill("SIGTERM"));
  let errors = "";
  child.stderr.setEncoding("utf8").on("data", (chunk) => (errors += chunk));
  await until(() => existsSync(ready));
  await until(() => errors.includes("Retrying") || child.exitCode !== null);
  assert.equal(child.exitCode, null, errors);
  assert.match(commands(), /probe=timeout/);
  for (const mode of ["failed", "partial", "paused", "running"]) {
    probe(mode);
    await until(() => commands().includes(`probe=${mode}`));
  }
  await until(() => errors.includes("All backend services are running"));
  assert.equal(errors.match(/Retrying/g)?.length, 1);
  assert.doesNotMatch(commands(), / stop | rm | compose .* logs /);
  probe("exited");
  await until(() => child.exitCode !== null);
  assert.deepEqual(await close, [1, null]);
  assert.match(errors, /Synchronization stack service stopped: mailpit/);
  assert.match(commands(), / stop --time 1 owned-1 owned-2 owned-3/);
  assert.doesNotMatch(commands(), /volume rm/);
});

test("a requested stop still works during a Docker status timeout", async (t) => {
  const { args, env, root, ready, trace } = fixture(t);
  writeFileSync(join(root, "mail-ready"), "");
  writeFileSync(join(root, "probe"), "timeout");
  const child = spawn("bash", [supervisor, ...args], { env, stdio: "ignore" });
  const close = once(child, "close");
  t.after(() => child.kill("SIGTERM"));
  await until(() => existsSync(ready));
  await until(() => readFileSync(trace, "utf8").includes("probe=timeout"));
  child.kill("SIGTERM");
  await until(() => child.exitCode !== null);
  assert.deepEqual(await close, [0, null]);
  assert.match(
    readFileSync(trace, "utf8"),
    / stop --time 1 owned-1 owned-2 owned-3/,
  );
});

test("the supervisor follows debug logs from its own backend container until shutdown", async (t) => {
  const { args, env, root, ready, trace } = fixture(t, {
    SITUATE_SYNC_LOG_LEVEL: "warn",
  });
  writeFileSync(join(root, "mail-ready"), "");
  const child = spawn("bash", [supervisor, "--debug-logs", ...args], {
    env,
    stdio: ["ignore", "pipe", "pipe"],
  });
  const close = once(child, "close");
  t.after(() => child.kill("SIGTERM"));
  let output = "";
  child.stdout.setEncoding("utf8").on("data", (chunk) => (output += chunk));
  await until(() => existsSync(ready) || child.exitCode !== null);
  assert.equal(existsSync(ready), true);
  writeFileSync(join(root, "emit-log"), "");
  await until(() => output.includes('"level":"DEBUG"'));
  assert.match(output, /"event":"probe_completed"/);
  assert.match(
    readFileSync(trace, "utf8"),
    new RegExp(`logs --follow ${env.SYNC_ID}`),
  );
  child.kill("SIGTERM");
  assert.deepEqual(await close, [0, null]);
  assert.equal(existsSync(join(root, "follower-stopped")), true);
});

test("the supervisor stages an explicitly selected private SMTP config without exposing its contents", async (t) => {
  const { args, env, root, ready, trace } = fixture(t);
  const config = join(root, "relay.json");
  const content = '{"password":"synthetic-smtp-password"}';
  writeFileSync(config, content, { mode: 0o600 });
  writeFileSync(join(root, "mail-ready"), "");
  const child = spawn("bash", [supervisor, ...args], {
    env: { ...env, SITUATE_SYNC_LOCAL_SMTP_FILE: config },
    stdio: "ignore",
  });
  const close = once(child, "close");
  t.after(() => child.kill("SIGTERM"));
  await until(() => existsSync(ready));
  const commands = readFileSync(trace, "utf8");
  assert.match(commands, /--file [^\n]*\/compose\.smtp\.yaml/);
  assert.doesNotMatch(commands, /relay\.json|synthetic-smtp-password/);
  child.kill("SIGTERM");
  assert.deepEqual(await close, [0, null]);
  assert.equal(readFileSync(config, "utf8"), content);
});

test("the supervisor rejects an SMTP config accessible to other users before building", (t) => {
  const { args, env, root, ready, trace } = fixture(t);
  const config = join(root, "relay.json");
  writeFileSync(config, "{}", { mode: 0o644 });
  const result = run(supervisor, args, {
    ...env,
    SITUATE_SYNC_LOCAL_SMTP_FILE: config,
  });
  assert.equal(result.status, 1);
  assert.match(
    result.stderr,
    /SMTP configuration must be a private regular file/,
  );
  assert.equal(existsSync(ready), false);
  assert.doesNotMatch(readFileSync(trace, "utf8"), / build /);
});

for (const cleanup of ["", "foreign-volume"]) {
  test(`disposable supervisor ${cleanup ? "leaves a foreign database untouched" : "removes its own database on stop"}`, async (t) => {
    const { args, env, root, ready, trace, project } = fixture(t, {
      CLEANUP: cleanup,
    });
    writeFileSync(join(root, "mail-ready"), "");
    const child = spawn("bash", [supervisor, "--disposable", ...args], {
      env,
      stdio: "ignore",
    });
    const close = once(child, "close");
    t.after(() => child.kill("SIGTERM"));
    await until(() => existsSync(ready));
    child.kill("SIGTERM");
    assert.deepEqual(await close, [cleanup ? 1 : 0, null]);

    const commands = readFileSync(trace, "utf8");
    assert.match(commands, /^initialize=--initialize$/m);
    assert.match(commands, /rm -f owned-1 owned-2 owned-3/);
    assert.match(commands, /network rm owned-net/);
    assert.doesNotMatch(commands, /image (save|load)|--volumes/);
    if (cleanup) assert.doesNotMatch(commands, /volume rm/);
    else assert.ok(commands.includes(`volume rm ${project}_pgdata`));
  });
}

test("the supervisor publishes nothing without one owned PostgreSQL container and canonical namespace", (t) => {
  for (const options of [
    { POSTGRES_ID: "" },
    { POSTGRES_ID: `${"a".repeat(64)}\n${"b".repeat(64)}` },
    { STORE_NAMESPACE: "" },
    { STORE_NAMESPACE: "AB".repeat(32) },
    { STORE_NAMESPACE: "ab".repeat(31) },
    { STORE_NAMESPACE: "unavailable" },
  ]) {
    const { args, root, env, ready } = fixture(t, options);
    writeFileSync(join(root, "mail-ready"), "");
    const result = run(supervisor, args, env);
    assert.equal(result.status, 1, result.stderr);
    assert.match(
      result.stderr,
      /Could not (identify the running PostgreSQL container|read the v1 namespace)/,
    );
    assert.equal(existsSync(ready), false);
  }
});

for (const cleanup of ["fail", "hang"]) {
  test(
    `requested shutdown reports unconfirmed cleanup (${cleanup})`,
    { timeout: 8000 },
    async (t) => {
      const { args, env, root, ready } = fixture(t, { CLEANUP: cleanup });
      writeFileSync(join(root, "mail-ready"), "");
      const child = spawn("bash", [supervisor, ...args], {
        env,
        stdio: "ignore",
      });
      const close = once(child, "close");
      t.after(() => child.kill("SIGTERM"));
      await until(() => existsSync(ready));
      const started = performance.now();
      child.kill("SIGTERM");
      assert.deepEqual(await close, [1, null]);
      assert.ok(performance.now() - started < 5000);
    },
  );
}

test("the stack supervisor rejects unrelated commands and remote Docker hosts", (t) => {
  const { root, project, env, trace } = fixture(t);
  const runner = fileURLToPath(new URL("docker-command.py", service));
  const settings = {
    ...env,
    STACK_WORK: join(realpathSync(root), "situate-sync.ABC12345"),
    STACK_PROJECT: project,
    STACK_ENDPOINT: env.ENDPOINT,
    SYNC_STACK_RUN: "ab".repeat(16),
  };
  for (const [command, overrides = {}] of [
    [["bash", "-c", "exit 0"]],
    [["docker", "--host", env.ENDPOINT, "run", "--privileged", "image"]],
    [["build", "--context", "remote"]],
    [["exec"]],
    [["build"], { STACK_ENDPOINT: "tcp://example.test" }],
    [["build"], { STACK_PROJECT: "--help" }],
    [["remove-network"], { STACK_NETWORK: "--help" }],
    [["stop-containers"], { STACK_IDS: "owned-1\n--help" }],
    [["namespace"], { STACK_CONTAINER: "--context" }],
    [["follow"], { STACK_CONTAINER: "--host=tcp://example.test" }],
    [
      ["postgres-tests"],
      { STACK_CONTAINER: env.POSTGRES_ID, STACK_BUILDER: "--privileged" },
    ],
    [["native-vm"], { STACK_JOURNEY: "--version" }],
  ]) {
    const result = spawnSync("python3", [runner, "0", ...command], {
      env: { ...settings, ...overrides },
      encoding: "utf8",
    });
    assert.equal(result.status, 1);
    assert.match(result.stderr, /Unsupported stack command/);
  }
  assert.equal(existsSync(trace), false);
});

test("invalid project names and remote Docker endpoints fail without mutating Docker", (t) => {
  const { args, env, trace } = fixture(t);
  assert.match(
    run(supervisor, ["--project", "--foreign", ...args.slice(2)], env).stderr,
    /Invalid Compose project/,
  );
  assert.equal(existsSync(trace), false);
  assert.match(
    run(supervisor, args, { ...env, DOCKER_HOST: "tcp://example.test:2375" })
      .stderr,
    /local Docker Unix socket/,
  );
  assert.equal(existsSync(trace), false);
  assert.match(
    run(supervisor, args, { ...env, ENDPOINT: "ssh://example.test" }).stderr,
    /local Docker Unix socket/,
  );
  assert.match(readFileSync(trace, "utf8"), /^context inspect [^\n]+\n$/);
});

test("an older or prerelease engine cannot start a stack", (t) => {
  const { args, env, trace } = fixture(t);
  for (const version of ["27.5.1", "28.0.0-rc.1"]) {
    const result = run(supervisor, args, { ...env, ENGINE_VERSION: version });
    assert.equal(result.status, 1);
    assert.match(result.stderr, /requires Docker Engine 28 or newer/);
  }
  assert.doesNotMatch(readFileSync(trace, "utf8"), / compose | build | up /);
});

test(
  "a stop during the build does not report confirmed project cleanup",
  { timeout: 8000 },
  async (t) => {
    const { args, env, root, ready, trace } = fixture(t, {
      WAIT_IN_BUILD: "yes",
    });
    const child = spawn("bash", [supervisor, ...args], {
      env,
      stdio: "ignore",
    });
    const close = once(child, "close");
    t.after(() => child.kill("SIGTERM"));
    await until(() => existsSync(join(root, "build")));
    child.kill("SIGTERM");
    assert.deepEqual(await close, [1, null]);
    assert.equal(existsSync(ready), false);
    assert.doesNotMatch(
      readFileSync(trace, "utf8"),
      / up | stop | network rm /,
    );
  },
);

test("a retained restart removes only the stopped services and network from one verified run", (t) => {
  const { args, env, root, trace, project } = fixture(t, {
    MODEL_STORE: "yes",
    FAIL_BUILD: "yes",
  });
  const volume = join(root, project + "_pgdata");
  const owner = createHash("sha256")
    .update(join(dirname(env.STACK_DIR), "sync"))
    .digest("hex");
  const stored = project + "/" + owner + "\n" + env.STORE_NAMESPACE + "\n";
  writeFileSync(volume, stored);
  writeFileSync(join(root, "stale"), "");
  writeFileSync(join(root, "stale-net"), "");

  for (const foreign of [
    "active",
    "restarting",
    "no-run",
    "inspect",
    "other-run",
    "other-tree",
    "unknown-service",
    "network",
    "endpoint",
    "volume",
    "mount",
    "attached-volume",
    "attached-network",
  ]) {
    writeFileSync(trace, "");
    const result = run(supervisor, args, { ...env, FOREIGN: foreign });
    assert.notEqual(result.status, 0, foreign);
    assert.doesNotMatch(
      readFileSync(trace, "utf8"),
      / rm | stop | build | up /,
      foreign,
    );
  }
  writeFileSync(trace, "");
  const failed = run(supervisor, ["--reset-database", ...args], {
    ...env,
    CLEANUP: "fail",
  });
  assert.notEqual(failed.status, 0);
  assert.match(readFileSync(trace, "utf8"), / rm [0-9a-f]{64} /);
  assert.doesNotMatch(
    readFileSync(trace, "utf8"),
    /network rm |volume rm | build | up /,
  );

  writeFileSync(trace, "");
  const result = run(supervisor, args, env);
  const commands = readFileSync(trace, "utf8");
  assert.ok(
    commands.includes(` rm ${env.SYNC_ID} ${env.POSTGRES_ID} ${env.MAIL_ID}\n`),
    result.stderr,
  );
  assert.ok(commands.includes(`network rm ${env.NETWORK_ID}\n`));
  assert.match(commands, / build /);
  assert.notEqual(
    result.status,
    0,
    "the failed build must still block startup",
  );
  assert.doesNotMatch(commands, / stop | rm -|volume rm | up /);
  assert.equal(readFileSync(volume, "utf8"), stored);
});

test("unverified project resources are not removed", (t) => {
  const { args, env, trace } = fixture(t);
  for (const resource of ["container", "network", "volume"]) {
    assert.match(
      run(supervisor, args, { ...env, FOREIGN: resource }).stderr,
      /Compose project/,
    );
    assert.doesNotMatch(
      readFileSync(trace, "utf8"),
      / build | up | stop | rm /,
    );
  }
});

test("smoke uses the supplied image ID unchanged and disposes its own volume on failure", (t) => {
  const { env, trace, image } = fixture(t, { API_ADDRESS: "0.0.0.0:43210" });
  const result = run(smoke, ["--image", image], env);
  assert.equal(result.status, 1, result.stderr);
  assert.match(result.stderr, /Missing loopback port/);
  const commands = readFileSync(trace, "utf8");
  assert.ok(commands.includes(`image inspect --format {{.Id}} ${image}`));
  assert.match(commands, /^initialize=$[\s\S]*^initialize=--initialize$/m);
  assert.doesNotMatch(
    commands,
    / image (?:tag|load|save|rm) | build | logs --tail |--volumes/,
  );
  assert.match(commands, /rm -f owned-1 owned-2 owned-3/);
  assert.match(commands, /network rm owned-net/);
  assert.match(commands, /volume rm situate-sync-smoke-[0-9a-f]+_pgdata/);
});
