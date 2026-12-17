import assert from "node:assert/strict";
import { repository, verifyMacosJob } from "./actions-adapter.mjs";
import { planPaths } from "./pipeline-plan.mjs";
import { validatePlan } from "./pipeline-state.mjs";
import { nativeSourceReceipts } from "./source-verification-evidence.mjs";

const repositoryId = 1455575895;
const workflowId = 417380313;
const revision = /^[a-f0-9]{40}$/;
const positive = (id) => Number.isSafeInteger(id) && id > 0;

function mergedPull(api, commit) {
  const matches = api(`commits/${commit}/pulls?per_page=100`);
  assert(
    Array.isArray(matches) && matches.length === 1,
    `Missing or ambiguous PR for ${commit}`,
  );
  const [pull] = matches;
  assert(
    positive(pull.number) &&
      pull.state === "closed" &&
      pull.merged_at &&
      pull.merge_commit_sha === commit &&
      pull.base?.ref === "main" &&
      pull.base.repo?.id === repositoryId &&
      pull.head?.repo?.id === repositoryId &&
      revision.test(pull.head.sha),
    `Expected a merged ${repository} PR for ${commit}`,
  );
  return pull;
}

function passed(item) {
  return item?.status === "completed" && item.conclusion === "success";
}

function verifyStatus(api, pull, lanes) {
  const headSHA = pull.head.sha;
  // Do not filter by success: a pending or failed rerun supersedes an older pass.
  const { workflow_runs: runs } = api(
    `actions/workflows/${workflowId}/runs?event=pull_request&head_sha=${headSHA}&per_page=1`,
  );
  const run = runs?.[0];
  assert(
    passed(run) &&
      positive(run.id) &&
      positive(run.run_attempt) &&
      run.workflow_id === workflowId &&
      run.path === ".github/workflows/verify.yml" &&
      run.event === "pull_request" &&
      run.repository?.id === repositoryId &&
      run.head_repository?.id === repositoryId &&
      run.head_sha === headSHA &&
      run.head_branch === pull.head.ref &&
      Array.isArray(run.pull_requests) &&
      (run.pull_requests.length === 0 ||
        (run.pull_requests.length === 1 &&
          run.pull_requests[0].number === pull.number)),
    `Verify did not pass for PR #${pull.number} at ${headSHA}`,
  );
  // A partial rerun keeps successful jobs from earlier attempts of this run.
  const { jobs, total_count: count } = api(
    `actions/runs/${run.id}/jobs?filter=latest&per_page=100`,
  );
  assert(
    Array.isArray(jobs) && jobs.length === count,
    `Incomplete job list for Verify run ${run.id}`,
  );
  function requiredJob(name) {
    const matches = jobs.filter((job) => job.name === name);
    const [job] = matches;
    assert(
      matches.length === 1 &&
        passed(job) &&
        job.run_id === run.id &&
        positive(job.run_attempt) &&
        job.run_attempt <= run.run_attempt,
      `${name} did not pass for PR #${pull.number} (Verify run ${run.id})`,
    );
    return job;
  }
  requiredJob("PR verification");
  for (const lane of lanes) {
    if (lane === "macos-compatibility") {
      assert.deepEqual(
        requiredJob(lane).labels,
        ["macos-15-intel"],
        `Unexpected Intel runner for PR #${pull.number}`,
      );
    } else {
      const arm = requiredJob(verifyMacosJob);
      assert(
        arm.labels?.length === 1 &&
          ["macos-latest", "xcode-27"].includes(arm.labels[0]),
        `Unexpected Apple Silicon runner for PR #${pull.number}`,
      );
      const steps = arm.steps.filter((step) => step.name === lane);
      assert(
        steps.length === 1 && passed(steps[0]),
        `${lane} did not pass for PR #${pull.number}`,
      );
    }
  }
  return {
    number: pull.number,
    headSHA,
    runId: run.id,
    runAttempt: run.run_attempt,
  };
}

export function checkPullRequestStatus(plan, execute) {
  validatePlan(plan);
  assert.equal(plan.workflow, "create");
  const baseline = plan.baseline.source;
  assert(revision.test(baseline));
  const git = (...args) => execute("git", args).trimEnd();
  const api = (path) =>
    JSON.parse(
      execute(
        "gh",
        ["api", "--hostname", "github.com", `repos/${repository}/${path}`],
        { timeout: 30_000 },
      ),
    );
  assert.equal(git("rev-parse", "HEAD"), plan.source);
  const history = git(
    "rev-list",
    "--first-parent",
    "--reverse",
    "--parents",
    `${baseline}..${plan.source}`,
  );
  const pulls = [];
  let previous = baseline;
  for (const line of history.split("\n")) {
    const [commit, parent, ...other] = line.split(" ");
    assert(
      revision.test(commit) && parent === previous && !other.length,
      "Expected contiguous squash merges since the completed release",
    );
    const pull = mergedPull(api, commit);
    const paths = git(
      "diff",
      "--name-only",
      "--no-renames",
      "-z",
      parent,
      commit,
      "--",
    )
      .split("\0")
      .filter(Boolean);
    const selection = planPaths(paths);
    const lanes = selection.lanes
      .filter((lane) => lane.host === "macos")
      .map((lane) => lane.id);
    pulls.push({
      commit,
      parent,
      appImpact: selection.appImpact,
      lanes,
      ...verifyStatus(
        api,
        pull,
        selection.iosSimulator ? [...lanes, "iOS Simulator smoke"] : lanes,
      ),
    });
    previous = commit;
  }
  const coverage = {
    baseline,
    source: plan.source,
    planDigest: plan.authorizationDigest,
    pulls,
  };
  nativeSourceReceipts(plan, coverage);
  return coverage;
}
