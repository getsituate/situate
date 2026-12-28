export const QUICK_BUDGET_MS = 5_000;
export const QUICK_EXECUTION_MS = 4_000;
export const BUILD_SLOTS = 2;

export function workerBudget(parallelism) {
  // Browser workers also need CPU for their browser and server processes.
  return Math.max(1, Math.min(4, Math.floor(parallelism / (2 * BUILD_SLOTS))));
}

export function chromiumWorkerBudget(parallelism, buildSlots = BUILD_SLOTS) {
  // A dedicated four-core runner can feed two browsers and their servers.
  if (buildSlots === 1 && parallelism >= 4)
    return Math.max(2, workerBudget(parallelism));
  return workerBudget(parallelism);
}

export function nativeCompilerBudget(parallelism, buildSlots = BUILD_SLOTS) {
  if (buildSlots !== 1) return workerBudget(parallelism);
  // A single native build can use two compiler jobs while reserving a core.
  return Math.max(1, Math.min(2, Math.floor(parallelism) - 1));
}

export function needsBuildLease(suite) {
  return (
    suite.command === "cargo" ||
    suite.command === "swift" ||
    ["browser", "coverage"].includes(suite.kind) ||
    [
      "npm-dependencies",
      "admin-vue",
      "admin-types",
      "admin-build",
      "client-vue",
      "client-executor-integration",
      "client-scripts-integration",
      "workshop-vue",
      "client-types",
      "workshop-types",
      "root-rust",
      "client-workspace-access-swift",
    ].includes(suite.id)
  );
}

export function isFeedbackSuite(suite) {
  return (
    suite.kind === "unit" ||
    new Set([
      "dev-tui-format",
      "root-lint",
      "root-format",
      "admin-types",
      "client-types",
      "client-architecture",
      "workshop-types",
      "client-format",
    ]).has(suite.id)
  );
}
