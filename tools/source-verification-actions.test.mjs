import assert from "node:assert/strict";
import test from "node:test";
import { digest, main } from "./actions-adapter.mjs";
import { planPaths } from "./pipeline-plan.mjs";
import { sealPlan } from "./pipeline-state.mjs";
import { checkPullRequestStatus } from "./source-verification-actions.mjs";
import { nativeSourceReceipts } from "./source-verification-evidence.mjs";

const baseline = "a".repeat(40);
const first = "b".repeat(40);
const source = "c".repeat(40);
const repo = { id: 1455575895 };
const success = { status: "completed", conclusion: "success" };
const appPath = "client/app/src/App.vue";
const plan = sealPlan({
  ...planPaths([appPath], { mode: "release" }),
  schemaVersion: 1,
  workflow: "create",
  repository: "getsituate/situate",
  source,
  base: first,
  baseline: { source: baseline, legacy: true },
});

function fixture() {
  const responses = new Map();
  function addPull(number, commit, head) {
    const pull = {
      number,
      state: "closed",
      merged_at: "2026-01-02T00:00:00Z",
      merge_commit_sha: commit,
      base: { ref: "main", sha: baseline, repo },
      head: { ref: `feature-${number}`, sha: head, repo },
    };
    const run = {
      ...success,
      id: 100 + number,
      run_attempt: 2,
      workflow_id: 417380313,
      path: ".github/workflows/verify.yml",
      event: "pull_request",
      repository: repo,
      head_repository: repo,
      head_sha: head,
      head_branch: pull.head.ref,
      pull_requests: [],
    };
    const job = { ...success, run_id: run.id, run_attempt: 2 };
    const arm = {
      ...job,
      name: "macos-arm64",
      labels: ["xcode-27"],
      run_attempt: 1,
      steps: ["macos-code", "macos-native", "iOS Simulator smoke"].map(
        (name) => ({
          name,
          ...success,
        }),
      ),
    };
    const intel = {
      ...job,
      name: "macos-compatibility",
      labels: ["macos-15-intel"],
    };
    const aggregate = { ...job, name: "PR verification" };
    const jobs = { jobs: [aggregate, arm, intel], total_count: 3 };
    const matches = [pull];
    responses.set(`commits/${commit}/pulls?per_page=100`, matches);
    responses.set(
      `actions/workflows/417380313/runs?event=pull_request&head_sha=${head}&per_page=1`,
      { workflow_runs: [run] },
    );
    responses.set(
      `actions/runs/${run.id}/jobs?filter=latest&per_page=100`,
      jobs,
    );
    return { matches, pull, run, arm, intel, aggregate, jobs };
  }
  const earlier = addPull(21, first, "d".repeat(40));
  const later = addPull(22, source, "e".repeat(40));
  const paths = new Map([
    [first, appPath],
    [source, appPath],
  ]);
  function execute(command, args) {
    if (command === "git") {
      if (args[0] === "rev-parse") return source;
      if (args[0] === "rev-list") {
        assert.equal(args.at(-1), `${baseline}..${source}`);
        return `${first} ${baseline}\n${source} ${first}\n`;
      }
      assert.equal(args[0], "diff");
      return paths.get(args.at(-2)) + "\0";
    }
    assert.equal(command, "gh");
    assert.deepEqual(args.slice(0, 3), ["api", "--hostname", "github.com"]);
    const path = args.at(-1).replace(/^repos\/getsituate\/situate\//, "");
    assert(responses.has(path), `Unexpected GitHub request: ${path}`);
    return JSON.stringify(responses.get(path));
  }
  return { earlier, later, execute, paths };
}

test("parallel squash merges use the latest Verify status for each final head, including partial reruns", () => {
  const { execute } = fixture();
  const coverage = checkPullRequestStatus(plan, execute);
  assert.deepEqual(
    coverage.pulls.map(({ number, runId, runAttempt }) => [
      number,
      runId,
      runAttempt,
    ]),
    [
      [21, 121, 2],
      [22, 122, 2],
    ],
  );
  const receipts = nativeSourceReceipts(plan, coverage);
  assert.deepEqual(
    receipts.map((r) => r.lane),
    ["macos-code", "macos-native", "macos-compatibility"],
  );
  assert(receipts.every((r) => !r.results));
  assert.throws(
    () =>
      nativeSourceReceipts(plan, {
        ...coverage,
        pulls: coverage.pulls.slice(1),
      }),
    /Gap/,
  );
});

test("only the protected main workflow can report PR status for its own commit", async () => {
  const { execute } = fixture();
  const env = {
    GITHUB_REPOSITORY: "getsituate/situate",
    GITHUB_REPOSITORY_ID: "1455575895",
    GITHUB_REF: "refs/heads/main",
    GITHUB_REF_PROTECTED: "true",
    GITHUB_SHA: source,
    GITHUB_EVENT_NAME: "push",
    GITHUB_WORKFLOW_REF:
      "getsituate/situate/.github/workflows/release-macos.yml@refs/heads/main",
    PIPELINE_PLAN: JSON.stringify(plan),
    PIPELINE_PLAN_DIGEST: digest(plan),
  };
  const check = (patch) =>
    main(
      ["check-pr-status", "--workflow", "create"],
      { ...env, ...patch },
      execute,
    );
  assert.deepEqual(await check({}), { source, verifiedPullRequests: [21, 22] });
  await assert.rejects(
    check({ GITHUB_REF_PROTECTED: "false" }),
    /protected main/,
  );
  await assert.rejects(
    check({ GITHUB_SHA: first }),
    /Unexpected release repository or source/,
  );
});

test("a documentation PR needs the green aggregate but no Mac jobs", () => {
  const { earlier, execute, paths } = fixture();
  paths.set(first, "docs/development/testing.md");
  earlier.arm.conclusion = earlier.intel.conclusion = "skipped";
  assert.deepEqual(checkPullRequestStatus(plan, execute).pulls[0].lanes, []);
  earlier.aggregate.conclusion = "failure";
  assert.throws(
    () => checkPullRequestStatus(plan, execute),
    /PR verification did not pass for PR #21/,
  );
});

test("release creation requires the simulator step for each PR with iOS changes", () => {
  for (const conclusion of ["skipped", "failure", "cancelled"]) {
    const { earlier, execute } = fixture();
    earlier.arm.steps.find(
      (step) => step.name === "iOS Simulator smoke",
    ).conclusion = conclusion;
    assert.throws(
      () => checkPullRequestStatus(plan, execute),
      /iOS Simulator smoke did not pass for PR #21/,
    );
  }
});

test("a green later PR cannot replace a missing, unrelated or failed earlier check", () => {
  for (const change of [
    (f) => {
      f.matches.length = 0;
    },
    (f) => {
      f.matches.push(f.pull);
    },
    (f) => {
      f.pull.merge_commit_sha = source;
    },
    (f) => {
      f.pull.head.repo = { id: 123 };
    },
    (f) => {
      f.pull.base.ref = "other";
    },
    (f) => {
      f.run.head_sha = source;
    },
    (f) => {
      f.run.workflow_id = 1;
    },
    (f) => {
      f.run.event = "push";
    },
    (f) => {
      f.run.pull_requests = [{ number: 22 }];
    },
    (f) => {
      f.run.status = "in_progress";
    },
    (f) => {
      f.run.conclusion = "failure";
    },
    (f) => {
      f.jobs.total_count++;
    },
    (f) => {
      f.aggregate.name = "another check";
    },
    (f) => {
      f.arm.labels = ["macos-15-intel"];
    },
    (f) => {
      f.arm.steps[0].conclusion = "skipped";
    },
    (f) => {
      f.arm.steps.pop();
    },
    (f) => {
      f.intel.run_id++;
    },
    (f) => {
      f.intel.labels = ["macos-latest"];
    },
    (f) => {
      f.intel.conclusion = "cancelled";
    },
  ]) {
    const { earlier, execute } = fixture();
    change(earlier);
    assert.throws(
      () => checkPullRequestStatus(plan, execute),
      /PR #21|PR for b{40}|Incomplete job list for Verify run 121/,
      String(change),
    );
  }
});
