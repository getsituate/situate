import { execFile } from "node:child_process";
import { promisify } from "node:util";
import {
  root as repositoryRoot,
  sourceFiles,
  suiteInventory,
} from "./test.mjs";
import {
  appAffected,
  hasSuiteInputRule,
  iosSimulatorAffected,
  requiresFullSelection,
  suiteSelectionReasons,
} from "./test-inputs.mjs";
import {
  supportedSuiteEnabled,
  suiteHost,
  suiteExecution,
  windowsNativeSuites,
} from "./test-scope.mjs";

const execute = promisify(execFile);
const families = [
  [
    "policy",
    "linux",
    [
      "root-format",
      "root-line-endings",
      "root-lint",
      "root-secrets",
      "root-history-secrets",
      "root-rust",
      "root-swift",
      "design-contracts",
      "requirements-catalog",
    ],
  ],
  [
    "tooling",
    "linux",
    [
      "runner-unit",
      "runner-integration",
      "runner-screenshot-review-browser",
      "delivery-unit",
      "delivery-migrations",
      "client-scripts-unit",
      "client-scripts-integration",
      "requirements-unit",
      "requirements-integration",
      "requirements-build",
      "requirements-browser",
      "design-unit",
      "design-website-unit",
      "pi-unit",
      "pi-mcp",
      "pi-test-hook",
      "dev-tui-unit",
      "dev-tui-format",
      "dev-tui-clippy",
      "backend-format",
      "backend-clippy",
      "backend-test",
      "sync-protocol",
      "backend-preflight",
    ],
  ],
  ["tooling-macos", "macos", ["dev-tui-macos"]],
  [
    "docker-integration",
    "linux",
    ["client-docker-context", "design-website-hosting", "backend-docker"],
    "host-docker",
  ],
  [
    "frontend",
    "linux",
    [
      "admin-vue",
      "admin-types",
      "admin-build",
      "client-vue",
      "client-types",
      "client-architecture",
      "client-plugin-sdk-reference",
      "client-user-guide",
    ],
  ],
  [
    "rust",
    "linux",
    [
      "client-agent-runtime",
      "client-migrations",
      "client-core",
      "client-format",
      "client-clippy",
    ],
  ],
  [
    "macos-code",
    "macos",
    [
      "client-browser-msedge",
      "client-core-macos",
      "client-host",
      "client-host-clippy",
      "client-dictation-swift",
      "client-workspace-access-swift",
    ],
  ],
  [
    "browser",
    "linux",
    [
      "admin-browser",
      "client-browser-chromium",
      "client-visual",
      "backend-email-visual",
      "client-executor-integration",
      "design-website-browser",
    ],
  ],
  ["browser-webkit", "linux", ["client-browser-webkit-smoke"]],
  [
    "macos-native",
    "macos",
    [
      "client-native",
      "client-agent-e2e",
      "client-onboarding-e2e",
      "client-plugins-e2e",
    ],
  ],
  [
    "macos-compatibility",
    "macos",
    ["client-native-compatibility", "client-dictation-recognition"],
  ],
  ["windows-native", "windows", windowsNativeSuites, "native"],
];

function validateMode(mode) {
  if (!["verify", "release"].includes(mode))
    throw new Error(`Unknown planning mode: ${mode}`);
}

// Only summarize explanations after every input has participated in suite selection.
function summarizeInputs(reasons, label) {
  const sampleSize = 24;
  if (reasons.length <= sampleSize) return reasons;
  return [
    ...reasons.slice(0, sampleSize),
    `${reasons.length - sampleSize} more ${label}`,
  ];
}

function laneReasons(suites) {
  const reasons = new Set(suites.flatMap((suite) => suite.reasons));
  const baselines = new Map();
  for (const reason of reasons) {
    const match =
      /^Input changed: (client\/app\/tests\/visual\/baselines\/[^/]+)\/.+\.png$/.exec(
        reason,
      );
    if (!match) continue;
    const directory = match[1];
    const entries = baselines.get(directory) ?? [];
    entries.push(reason);
    baselines.set(directory, entries);
  }
  // Actions jobs pass this plan in an environment variable with a per-string size limit.
  for (const [directory, entries] of baselines) {
    if (entries.length < 2) continue;
    for (const entry of entries) reasons.delete(entry);
    reasons.add(
      `Inputs changed: ${entries.length} visual baselines in ${directory}/`,
    );
  }
  const paths = [];
  const other = [];
  for (const reason of reasons) {
    if (reason.startsWith("Input changed: ")) paths.push(reason);
    else other.push(reason);
  }
  return [...summarizeInputs(paths, "changed inputs"), ...other];
}

export function validateLaneInventory(inventory) {
  const mandatory = new Map();
  for (const suite of inventory.filter(
    (suite) =>
      supportedSuiteEnabled(suite) ||
      ["client-visual", "backend-email-visual"].includes(suite.id),
  )) {
    if (mandatory.has(suite.id))
      throw new Error(`Duplicate supported suite: ${suite.id}`);
    if (!hasSuiteInputRule(suite))
      throw new Error(`Missing input rule: ${suite.id}`);
    mandatory.set(suite.id, suite);
  }
  const assigned = new Set();
  for (const [lane, host, ids, execution] of families) {
    for (const id of ids) {
      const suite = mandatory.get(id);
      if (!suite)
        throw new Error(
          `Expected supported suite missing from inventory: ${id} (${lane})`,
        );
      if (assigned.has(id)) throw new Error(`Ambiguous lane assignment: ${id}`);
      if (host !== suiteHost(suite))
        throw new Error(`Inconsistent suite host assignment: ${id}`);
      if (
        (execution ?? (host === "macos" ? "native" : "container")) !==
        suiteExecution(suite)
      )
        throw new Error(`Inconsistent suite execution assignment: ${id}`);
      assigned.add(id);
    }
  }
  for (const id of mandatory.keys()) {
    if (!assigned.has(id)) throw new Error(`Missing lane assignment: ${id}`);
  }
  return [...mandatory.values()];
}

function select(paths, { mode, inventory, appImpact }) {
  validateMode(mode);
  const mandatory = validateLaneInventory(inventory);
  const full = mode === "release" && appImpact;
  const selected = mandatory.flatMap((suite) => {
    // macOS release verification does not qualify the sync service.
    if (
      mode === "release" &&
      (suiteHost(suite) === "windows" ||
        suite.project === "backend" ||
        suite.id === "client-visual")
    )
      return [];
    const reasons = suiteSelectionReasons(suite, paths);
    const family = families.find(([, , ids]) => ids.includes(suite.id))[0];
    if (
      appImpact &&
      ["macos-code", "macos-native", "macos-compatibility"].includes(family)
    )
      reasons.push("Complete native verification for a desktop release.");
    else if (
      full &&
      suite.id !== "design-website-browser" &&
      (["frontend", "rust", "browser", "browser-webkit"].includes(family) ||
        [
          "root-rust",
          "root-swift",
          "delivery-unit",
          "delivery-migrations",
          "client-scripts-unit",
          "client-scripts-integration",
        ].includes(suite.id))
    )
      reasons.push("Complete macOS source verification for an app release.");
    return reasons.length ? [{ ...suite, reasons }] : [];
  });
  const lanes = families.flatMap(([id, host, ids, execution]) => {
    const suites = selected.filter((suite) => ids.includes(suite.id));
    let timeoutSeconds = 600;
    if (suites.some(({ id: suiteId }) => suiteId === "client-visual")) {
      timeoutSeconds = 3600;
    } else if (id === "macos-compatibility") {
      // Cold Intel builds can consume the full 30 minutes before the smoke test starts.
      timeoutSeconds = 2700;
    } else if (
      [
        "rust",
        "browser",
        "browser-webkit",
        "macos-code",
        "macos-native",
      ].includes(id)
    ) {
      timeoutSeconds = 1800;
    }
    return suites.length
      ? [
          {
            id,
            host,
            ...(execution ? { execution } : {}),
            timeoutSeconds: id === "windows-native" ? 3015 : timeoutSeconds,
            suites: suites.map((suite) => suite.id),
            reasons: laneReasons(suites),
          },
        ]
      : [];
  });
  return {
    appImpact,
    ...(mode === "verify"
      ? { iosSimulator: paths.some(iosSimulatorAffected) }
      : {}),
    lanes,
    reasons: [
      ...summarizeInputs(
        paths
          .filter(requiresFullSelection)
          .map(
            (path) =>
              `Conservative supported selection for unclassified input: ${path}`,
          ),
        "unclassified inputs",
      ),
      ...(full
        ? ["Cumulative app changes require complete macOS source verification."]
        : []),
    ],
  };
}

function validatePaths(paths) {
  if (
    !Array.isArray(paths) ||
    paths.some(
      (path) =>
        typeof path !== "string" ||
        !path ||
        path.startsWith("/") ||
        path.includes("\\") ||
        path.split("/").some((part) => part === ".." || part === "." || !part),
    )
  )
    throw new Error("Changed paths must be repository-relative file paths.");
  return [...new Set(paths)].sort((a, b) => (a < b ? -1 : a > b ? 1 : 0));
}

export function planPaths(paths, { mode = "verify" } = {}) {
  paths = validatePaths(paths);
  return select(paths, {
    mode,
    inventory: suiteInventory(sourceFiles(repositoryRoot), "darwin"),
    appImpact: paths.some((path) => appAffected(path)),
  });
}

export async function createPlan({
  root = repositoryRoot,
  source,
  base,
  mode = "verify",
  changedPaths,
  completedSource,
} = {}) {
  validateMode(mode);
  const git = async (...args) =>
    (
      await execute("git", args, {
        cwd: root,
        encoding: "utf8",
        maxBuffer: 32 * 1024 * 1024,
      })
    ).stdout;
  const commit = async (sha, label) => {
    if (typeof sha !== "string" || !/^(?:[a-f0-9]{40}|[a-f0-9]{64})$/.test(sha))
      throw new Error(`${label} must be an exact full commit SHA.`);
    const resolved = (
      await git("rev-parse", "--verify", "--end-of-options", `${sha}^{commit}`)
    ).trim();
    if (resolved !== sha)
      throw new Error(`${label} must identify a commit, not a tag.`);
    return resolved;
  };
  source = await commit(source, "source");
  base = await commit(base, "base");
  if ((await git("rev-parse", "--is-shallow-repository")).trim() !== "false")
    throw new Error(
      "Planning requires complete Git history; shallow repositories are unsupported.",
    );
  const diff = async (from) =>
    (await git("diff", "--name-only", "--no-renames", "-z", from, source, "--"))
      .split("\0")
      .filter(Boolean);
  const ancestor = (await git("merge-base", base, source)).trim();
  const actualPaths = await diff(ancestor);
  const paths =
    changedPaths === undefined ? actualPaths : validatePaths(changedPaths);
  if (
    changedPaths !== undefined &&
    JSON.stringify(paths) !== JSON.stringify(validatePaths(actualPaths))
  )
    throw new Error("Changed paths do not match the exact source comparison.");
  let appPaths = paths;
  if (mode === "release") {
    completedSource = await commit(completedSource, "completedSource");
    await git("merge-base", "--is-ancestor", completedSource, source);
    appPaths = await diff(completedSource);
  }
  const files = (await git("ls-tree", "-r", "--name-only", "-z", source))
    .split("\0")
    .filter(Boolean);
  return {
    schemaVersion: 1,
    source,
    base,
    ...select(paths, {
      mode,
      inventory: suiteInventory(files, "darwin"),
      appImpact: appPaths.some((path) => appAffected(path)),
    }),
  };
}
