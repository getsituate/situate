import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import {
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { planPaths } from "./pipeline-plan.mjs";

const path = ".github/workflows/deploy-backend.yml";
const workflow = readFileSync(new URL(`../${path}`, import.meta.url), "utf8");
const [, verify, publish] = workflow.split(
  /^ {2}(?:verify|publish|promote|deploy):$/m,
);
const source = "a".repeat(40);
const imageId = `sha256:${"b".repeat(64)}`;
const image = "ghcr.io/getsituate/situate-backend";
const hash = (content) => createHash("sha256").update(content).digest("hex");
const shellAvailable =
  process.platform !== "win32" &&
  spawnSync("bash", ["-c", "command -v python3 && command -v sha256sum"])
    .status === 0;

function run(name, env, stubs = "") {
  const step = workflow.split(`name: ${name}\n`)[1];
  assert.ok(step, name);
  const script = step.match(/^ {8}run: \|\n((?: {10}[^\n]*\n|\n)+)/m);
  assert.ok(script, name);
  const result = spawnSync(
    "bash",
    [
      "-euo",
      "pipefail",
      "-c",
      `${stubs}\n${script[1].replace(/^ {10}/gm, "")}`,
    ],
    {
      env: { PATH: process.env.PATH, ...env },
      encoding: "utf8",
    },
  );
  assert.ifError(result.error);
  return result;
}

function fixture(t) {
  const scratch = mkdtempSync(join(tmpdir(), "backend-image-contract-"));
  t.after(() => rmSync(scratch, { recursive: true, force: true }));
  const output = join(scratch, "output");
  const env = {
    IMAGE: image,
    PLATFORM: "linux/amd64",
    GITHUB_EVENT_NAME: "push",
    GITHUB_REPOSITORY: "getsituate/situate",
    GITHUB_REF: "refs/heads/main",
    GITHUB_WORKFLOW_REF:
      "getsituate/situate/.github/workflows/deploy-backend.yml@refs/heads/main",
    GITHUB_SHA: source,
    REF_PROTECTED: "true",
    WORKFLOW_SHA: source,
    GITHUB_EVENT_PATH: join(scratch, "event.json"),
    REPOSITORY: JSON.stringify({
      full_name: "getsituate/situate",
      default_branch: "main",
    }),
    BRANCH: JSON.stringify({
      name: "main",
      protected: true,
      commit: { sha: source },
    }),
    GITHUB_OUTPUT: output,
    GITHUB_STEP_SUMMARY: join(scratch, "summary"),
    GITHUB_RUN_ID: "123",
    GITHUB_RUN_ATTEMPT: "1",
    GITHUB_SERVER_URL: "https://github.com",
    GITHUB_ACTOR: "operator",
    GITHUB_ACTOR_ID: "17",
    GH_TOKEN: "fixture-token",
    RUNNER_TEMP: scratch,
    TEST_IDENTITY: `${imageId} linux/amd64 ${source}`,
  };
  writeFileSync(
    env.GITHUB_EVENT_PATH,
    JSON.stringify({ repository: JSON.parse(env.REPOSITORY) }),
  );
  return { scratch, output, env };
}

const gh = `gh() {
  case "$*" in
    'api --hostname github.com repos/getsituate/situate/branches/main') printf '%s' "$BRANCH";;
    'api --hostname github.com repos/getsituate/situate') printf '%s' "$REPOSITORY";;
    'api --hostname github.com repos/getsituate/situate/environments/backend-image-publication')
      [[ -n "$PROTECTION" ]] && printf '%s' "$PROTECTION";;
    'api --hostname github.com repos/getsituate/situate/environments/backend-image-publication/deployment-branch-policies')
      [[ -n "$POLICIES" ]] && printf '%s' "$POLICIES";;
    *) return 99;;
  esac
}`;

test("only the production deploy step can pass the public analytics token", () => {
  const [before, delivery] = workflow.split(
    "      - run: python3 -B infrastructure/backend/deploy.py deploy\n",
  );
  assert.doesNotMatch(before, /POSTHOG/);
  assert.match(
    delivery,
    /BACKEND_POSTHOG_ENABLED: \$\{\{ vars\.BACKEND_POSTHOG_ENABLED \}\}/,
  );
  assert.match(
    delivery,
    /SITUATE_POSTHOG_TOKEN: \$\{\{ vars\.BACKEND_POSTHOG_ENABLED == 'true' && vars\.SITUATE_POSTHOG_TOKEN \|\| '' \}\}/,
  );
});

test("protected main automatically tests, publishes and deploys in one run", () => {
  assert.match(
    workflow,
    /^on:\n {2}push:\n {4}branches: \[main\]\n {2}workflow_dispatch:/m,
  );
  assert.doesNotMatch(
    workflow,
    /approvals|required_reviewers|BACKEND_REVIEW|BACKEND_PUBLICATION/,
  );
  assert.doesNotMatch(
    verify,
    /packages: write|docker (?:image )?push|environment:/,
  );
  assert.match(verify, /packages: read/);
  assert.doesNotMatch(workflow, /rollback/);
  assert.match(verify, /needs\.plan\.outputs\.needed == 'true'/);
  assert.match(publish, /^ {4}needs: verify$/m);
  assert.match(verify, /&publication_policy[\s\S]*actions\/checkout/);
  assert.match(
    publish,
    /\*publication_policy[\s\S]*Verify the publication environment identity[\s\S]*actions\/download-artifact/,
  );
  assert.match(
    publish,
    /^ {4}environment: backend-image-publication\n {4}concurrency:\n {6}group: backend-image-publication\n {6}cancel-in-progress: false$/m,
  );
  assert.match(
    publish,
    /^ {4}permissions:\n {6}actions: read\n {6}contents: read\n {6}packages: write$/m,
  );
  assert.doesNotMatch(
    publish,
    /actions\/checkout|docker buildx build|^\s+cargo |secrets\./m,
    "the publisher does not run from a source checkout",
  );
  for (const action of workflow.matchAll(/^ +(?:- )?uses: (\S+)$/gm))
    assert.match(
      action[1],
      /^actions\/(checkout|upload-artifact|download-artifact)@[a-f0-9]{40}$/,
    );
  for (const mode of ["verify", "release"]) {
    const plan = planPaths([path, "tools/backend-image-publication.test.mjs"], {
      mode,
    });
    assert.equal(plan.appImpact, false);
    assert.deepEqual(plan.reasons, []);
    assert.ok(plan.lanes.some(({ suites }) => suites.includes("runner-unit")));
  }
});

test("blue-green delivery uses the verified publisher and cannot run for package setup", () => {
  const slots = workflow.split("\n  slots:\n")[1].split("\n  verify:\n")[0];
  const promote = workflow.split("\n  promote:\n")[1].split("\n  deploy:\n")[0];
  for (const job of [slots, promote]) {
    assert.match(job, /vars\.HOSTING_TOPOLOGY == 'blue-green'/);
    assert.match(job, /environment: hosting-production/);
    assert.doesNotMatch(job, /packages: write/);
  }
  assert.match(
    slots,
    /github\.event_name == 'push' \|\| inputs\.operation == 'rollout'/,
  );
  assert.match(verify, /needs\.slots\.outputs\.image/);
  assert.match(promote, /needs\.slots\.result == 'success'/);
  assert.match(
    promote,
    /outputs\.replace == 'true' && needs\.verify\.result == 'success' && needs\.publish\.result == 'success'/,
  );
  assert.match(
    promote,
    /group: hosting-production\s+cancel-in-progress: false/,
  );
  assert.match(
    promote,
    /BACKEND_RECEIPT_SHA256: \$\{\{ needs\.publish\.outputs\.receipt \}\}/,
  );
});

test("initial package creation cannot access or deploy to a host", () => {
  const inventory = workflow.split("  inventory:\n")[1].split("  plan:\n")[0];
  const deploy = workflow.split("\n  deploy:\n")[1];
  for (const job of [inventory, deploy])
    assert.match(
      job,
      /if: >-\s+(?:!cancelled\(\) && )?inputs\.operation != 'prepare-package' &&/,
    );
  const gate = verify.split("    runs-on:")[0].replace(/\s+/g, " ");
  assert.ok(
    gate.includes(
      "(needs.plan.result == 'skipped' && github.event_name == 'workflow_dispatch' && " +
        "inputs.operation == 'prepare-package' && github.repository == 'getsituate/situate' && " +
        "github.ref == 'refs/heads/main' && github.ref_protected && github.workflow_sha == github.sha && " +
        "github.run_attempt == 1 && vars.BACKEND_PACKAGE_SETUP_SHA == github.sha && " +
        "vars.BACKEND_VOLUME_ID == '' && vars.BACKEND_DEPLOY_ENABLED == '')",
    ),
  );
  assert.match(
    publish,
    /if: \$\{\{ !cancelled\(\) && needs\.verify\.result == 'success' \}\}/,
  );
  assert.doesNotMatch(
    verify,
    /secrets\.|backend-production|hosting-production/,
  );
});

test(
  "source selection refuses stale, unprotected and forged events",
  { skip: !shellAvailable },
  (t) => {
    const { env } = fixture(t);
    const check = (overrides = {}) =>
      run("Validate source", { ...env, ...overrides }, gh);
    const valid = check();
    assert.equal(valid.status, 0, valid.stderr);
    assert.equal(check({ GITHUB_EVENT_NAME: "workflow_dispatch" }).status, 0);
    for (const invalid of [
      { GITHUB_EVENT_NAME: "pull_request" },
      { GITHUB_SERVER_URL: "https://github.example.com" },
      { GITHUB_REPOSITORY: "fork/situate" },
      { GITHUB_REF: "refs/tags/main" },
      { REF_PROTECTED: "false" },
      { GITHUB_WORKFLOW_REF: `${env.GITHUB_WORKFLOW_REF}-other` },
      { GITHUB_SHA: "refs/heads/main", WORKFLOW_SHA: "refs/heads/main" },
      { WORKFLOW_SHA: "c".repeat(40) },
      { BRANCH: env.BRANCH.replace(source, "c".repeat(40)) },
      { BRANCH: env.BRANCH.replace("true", "false") },
      { BRANCH: "{}" },
      { GITHUB_EVENT_PATH: "/missing-event" },
    ])
      assert.notEqual(check(invalid).status, 0, JSON.stringify(invalid));
  },
);

test(
  "publication rejects missing protection, broader ref rules and any rerun",
  { skip: !shellAvailable },
  (t) => {
    const { env, output } = fixture(t);
    const environment = {
      id: 42,
      name: "backend-image-publication",
      protection_rules: [{ type: "branch_policy" }],
      deployment_branch_policy: {
        protected_branches: false,
        custom_branch_policies: true,
      },
    };
    const mainOnly = [{ name: "main", type: "branch" }];
    const policies = (rules) =>
      JSON.stringify({ total_count: rules.length, branch_policies: rules });
    const check = (overrides = {}) =>
      run(
        "Validate publication environment",
        {
          ...env,
          PROTECTION: JSON.stringify(environment),
          POLICIES: policies(mainOnly),
          ...overrides,
        },
        gh,
      );
    for (const invalid of [
      { PROTECTION: "", PUBLICATION_ENABLED: "true" },
      { PROTECTION: JSON.stringify({ ...environment, name: "other" }) },
      {
        PROTECTION: JSON.stringify({
          ...environment,
          deployment_branch_policy: {
            protected_branches: true,
            custom_branch_policies: false,
          },
        }),
      },
      { POLICIES: "" },
      { POLICIES: policies([{ name: "main", type: "tag" }]) },
      { POLICIES: policies([{ name: "*", type: "branch" }]) },
      { POLICIES: policies([...mainOnly, { name: "release", type: "tag" }]) },
    ])
      assert.notEqual(check(invalid).status, 0, JSON.stringify(invalid));
    const rerun = check({ GITHUB_RUN_ATTEMPT: "2" });
    assert.notEqual(rerun.status, 0);
    assert.ok(rerun.stderr.includes(`${image}:sha-${source}-123-1`));
    assert.throws(() => readFileSync(output), { code: "ENOENT" });
    const valid = check();
    assert.equal(valid.status, 0, valid.stderr);
    assert.equal(readFileSync(output, "utf8"), "environment_id=42\n");
  },
);

test(
  "publication requires the original main-only environment",
  { skip: !shellAvailable },
  (t) => {
    const { env } = fixture(t);
    const check = (id) =>
      run("Verify the publication environment identity", {
        ...env,
        VERIFIED_ENVIRONMENT_ID: "42",
        ENVIRONMENT_ID: id,
      });
    assert.equal(check("42").status, 0);
    for (const id of ["41", ""]) assert.notEqual(check(id).status, 0);
  },
);

test(
  "upgrade rehearsal fetches only the installed package by digest",
  { skip: !shellAvailable },
  (t) => {
    const { env, output } = fixture(t);
    const ref = `${image}@sha256:${"f".repeat(64)}`;
    const fetch = (previous) =>
      run(
        "Fetch the installed backend by digest",
        { ...env, PREVIOUS: previous, EXPECTED: ref, TEST_ID: imageId },
        `docker() {
        case "$1 $2" in
          'login ghcr.io') [[ $(cat) == fixture-token ]];;
          'pull --platform') [[ "$3" == linux/amd64 && "$4" == "$EXPECTED" && -z "\${GH_TOKEN+x}" ]];;
          'image inspect') [[ "$5" == "$EXPECTED" ]] && printf '%s' "$TEST_ID";;
          *) return 99;;
        esac
      }`,
      );
    for (const invalid of [
      "",
      image + ":latest",
      ref.replace("getsituate", "other"),
    ])
      assert.notEqual(fetch(invalid).status, 0);
    const result = fetch(ref);
    assert.equal(result.status, 0, result.stderr);
    assert.equal(readFileSync(output, "utf8"), `image_id=${imageId}\n`);
  },
);

test(
  "only the smoked image ID is archived and the publisher rejects a mismatched handoff",
  { skip: !shellAvailable },
  (t) => {
    const { scratch, output, env } = fixture(t);
    const build = `git() { [[ "$*" == "archive $GITHUB_SHA:services/backend" ]]; }
  bash() { [[ "$*" == "services/backend/docker-smoke.sh --image $TEST_ID" ]] && touch "$RUNNER_TEMP/smoked"; }
  awk() { printf 'caddy@sha256:%064d' 0; }
  python3() {
    if [[ "$*" == "services/backend/docker-command.py 0 admin" ]]; then
      [[ "$STACK_WORK" == "$RUNNER_TEMP"/situate-sync.* ]] || return 99
      mkdir "$STACK_WORK/admin"
      printf '%s' "$STACK_WORK/admin" > "$RUNNER_TEMP/context"
      return
    fi
    local expected="-B infrastructure/backend/hosted_smoke.py $TEST_ID"
    if [[ "$BACKEND_ACTION" == rollout ]]; then expected+=" --previous $PREVIOUS_ID"; fi
    [[ "$*" == "$expected" ]] || return 99
    touch "$RUNNER_TEMP/hosted"
    printf 'Passed.\\n{"postgres_version_num":170012}\\n'
  }
  docker() {
    case "$1 $2" in
      'pull --platform') [[ "$3" == "linux/amd64" && "$4" == caddy@sha256:* ]];;
      'buildx build') [[ "$*" == *' --platform linux/amd64 --load '* && "$*" == *" --build-context admin=$(<"$RUNNER_TEMP/context") "* ]];;
      'image inspect') printf '%s' "$TEST_IDENTITY";;
      'image save') [[ "$5" == "$TEST_ID" && -f "$RUNNER_TEMP/smoked" && -f "$RUNNER_TEMP/hosted" ]] && printf archive > "$4";;
      *) return 99;;
    esac
  }`;
    const first = (action) =>
      run(
        "Build, smoke-test and save the image",
        {
          ...env,
          GITHUB_OUTPUT: join(scratch, "first"),
          TEST_ID: imageId,
          BACKEND_ACTION: action,
          PREVIOUS_ID: "",
        },
        build,
      );
    assert.notEqual(first("rollout").status, 0);
    assert.notEqual(first("rollback").status, 0);
    assert.equal(first("bootstrap").status, 0);
    assert.equal(first("prepare-package").status, 0);
    const built = run(
      "Build, smoke-test and save the image",
      {
        ...env,
        TEST_ID: imageId,
        BACKEND_ACTION: "rollout",
        PREVIOUS_ID: `sha256:${"e".repeat(64)}`,
      },
      build,
    );
    assert.equal(built.status, 0, built.stderr);
    assert.equal(
      readFileSync(output, "utf8"),
      `format={"postgres_version_num":170012}\nimage_id=${imageId}\narchive_sha256=${hash("archive")}\n`,
    );
    mkdirSync(join(scratch, "backend-image"));
    const archive = join(scratch, "backend-image", "backend-image.tar");
    writeFileSync(archive, readFileSync(join(scratch, "backend-image.tar")));
    const load = `docker() {
    case "$1 $2" in
      'image load') [[ "$4" == "$RUNNER_TEMP/backend-image/backend-image.tar" ]] && touch "$RUNNER_TEMP/loaded";;
      'image inspect') [[ "$5" == "$IMAGE_ID" && -f "$RUNNER_TEMP/loaded" ]] && printf '%s' "$TEST_IDENTITY";;
      *) return 99;;
    esac
  }`;
    const check = (overrides = {}) =>
      run(
        "Load and verify the tested image",
        {
          ...env,
          IMAGE_ID: imageId,
          ARCHIVE_SHA256: hash("archive"),
          ...overrides,
        },
        load,
      );
    assert.equal(check({ ARCHIVE_SHA256: "c".repeat(64) }).status, 1);
    assert.throws(() => readFileSync(join(scratch, "loaded")), {
      code: "ENOENT",
    });
    assert.equal(check().status, 0);
    for (const identity of [
      env.TEST_IDENTITY.replace("amd64", "arm64"),
      env.TEST_IDENTITY.replace(imageId, `sha256:${"d".repeat(64)}`),
      env.TEST_IDENTITY.replace(source, "c".repeat(40)),
    ])
      assert.notEqual(check({ TEST_IDENTITY: identity }).status, 0);
  },
);

test(
  "publisher rechecks main before writes and reports the verified manifest digest",
  { skip: !shellAvailable },
  (t) => {
    const { scratch, output, env } = fixture(t);
    const tag = `${image}:sha-${source}-123-1`;
    const manifest = JSON.stringify({
      schemaVersion: 2,
      config: { digest: imageId },
      layers: [{ digest: `sha256:${"e".repeat(64)}` }],
    });
    const digest = `sha256:${hash(manifest)}`;
    const reference = `${image}@${digest}`;
    const receipt = `sha-${source}-123-1: digest: ${digest} size: 345`;
    const check = (overrides = {}) =>
      run(
        "Publish and verify the registry digest",
        {
          ...env,
          IMAGE_ID: imageId,
          TAG_MANIFEST: manifest,
          DIGEST_MANIFEST: manifest,
          TAG: tag,
          REFERENCE: reference,
          PUSH_RECEIPT: receipt,
          PUSH_STATUS: "0",
          ...overrides,
        },
        `${gh}
  docker() {
    case "$1 $2" in
      'image tag') [[ "$3 $4" == "$IMAGE_ID $TAG" ]];;
      'login ghcr.io') [[ -z "\${GH_TOKEN+x}" && $(cat) == fixture-token ]] && touch "$RUNNER_TEMP/login";;
      'image push')
        [[ $# == 3 && "$3" == "$TAG" ]] || return 99
        grep -Fq "$TAG" "$GITHUB_STEP_SUMMARY" || return 99
        printf '%s\n' "$TAG" >> "$RUNNER_TEMP/pushes"
        printf '%s\n' "$PUSH_RECEIPT"
        return "$PUSH_STATUS";;
      'buildx imagetools')
        case "$*" in
          "buildx imagetools inspect --raw $TAG") printf '%s' "$TAG_MANIFEST";;
          "buildx imagetools inspect --raw $REFERENCE") printf '%s' "$DIGEST_MANIFEST";;
          *) return 99;;
        esac;;
      *) return 99;;
    esac
  }`,
      );
    assert.notEqual(
      check({ BRANCH: env.BRANCH.replace(source, "c".repeat(40)) }).status,
      0,
    );
    assert.notEqual(
      check({ REPOSITORY: env.REPOSITORY.replace('"main"', '"other"') }).status,
      0,
    );
    assert.throws(() => readFileSync(join(scratch, "login")), {
      code: "ENOENT",
    });
    const rejected = [
      { PUSH_STATUS: "1" },
      { PUSH_RECEIPT: "" },
      { PUSH_RECEIPT: receipt.replace("-123-1", "-123-2") },
      { PUSH_RECEIPT: `${receipt}\n${receipt}` },
      { PUSH_RECEIPT: receipt.replace(digest, `sha256:${"d".repeat(64)}`) },
      { TAG_MANIFEST: JSON.stringify({ schemaVersion: 2, manifests: [] }) },
      { TAG_MANIFEST: manifest.replace(imageId, `sha256:${"c".repeat(64)}`) },
      { TAG_MANIFEST: `${manifest}\n` },
      { DIGEST_MANIFEST: `${manifest}\n` },
    ];
    for (const invalid of rejected) {
      assert.notEqual(check(invalid).status, 0, JSON.stringify(invalid));
      assert.throws(() => readFileSync(output), { code: "ENOENT" });
    }
    assert.equal(
      readFileSync(join(scratch, "pushes"), "utf8"),
      `${tag}\n`.repeat(rejected.length),
    );
    assert.ok(readFileSync(env.GITHUB_STEP_SUMMARY, "utf8").includes(tag));
    const result = check();
    assert.equal(result.status, 0, result.stderr);
    const provenance = readFileSync(
      join(scratch, "backend-image-provenance.json"),
      "utf8",
    );
    assert.equal(
      readFileSync(output, "utf8"),
      `receipt=sha256:${hash(provenance)}\nimage_ref=${reference}\n`,
    );
    assert.doesNotMatch(provenance, /fixture-token/);
    const { source_sha, platform, image_ref, image_id } =
      JSON.parse(provenance);
    assert.deepEqual(
      [source_sha, platform, image_ref, image_id],
      [source, "linux/amd64", reference, imageId],
    );
  },
);
