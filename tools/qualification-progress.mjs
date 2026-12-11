import assert from "node:assert/strict";
import {
  constants,
  openSync,
  closeSync,
  fstatSync,
  lstatSync,
  readSync,
  realpathSync,
  writeSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { basename, dirname, join, resolve } from "node:path";
import { isUpdaterObservation } from "../client/scripts/qualification-updater-observation.mjs";

const maxBytes = 1024 * 1024;
const maxEvents = 4096;
const phases = new Set([
  "desktop",
  "candidate_payload",
  "prepare",
  "install",
  "journeys",
  "update",
  "inspect",
  "cleanup",
]);
const commands = new Set([
  "none",
  "accessibility",
  "finder_install",
  "process",
  "route",
  "mount",
  "detach",
  "gatekeeper",
  "stapler",
  "codesign",
  "copy",
  "archive",
  "identity",
  "architecture",
  "quarantine",
  "launch",
  "terminate",
  "updater",
  "upgrade_step",
  "journey_step",
]);
const upgradeSteps = new Set([
  "open_workspace",
  "save_predecessor_note",
  "create_unsaved_draft",
  "dismiss_draft_save_error",
  "verify_unsaved_editor",
  "open_update",
  "confirm_first_install",
  "confirm_running_actions",
  "observe_unsaved_dialog",
  "find_cancel",
  "press_cancel",
  "verify_cancellation",
  "retry_install",
  "reopen_workspace",
  "reopen_conversation",
  "reopen_plugin",
  "reopen_note",
  "verify_reopened_note",
]);
const journeySteps = new Set([
  "create_workspace",
  "configure_provider",
  "complete_onboarding",
  "edit_note",
  "open_second_workspace",
  "close_workspace",
  "open_plugins",
  "create_plugin",
  "use_plugin",
  "restore_conversation",
  "restore_plugin",
  "restore_note",
]);

function isStepObservation(code, steps) {
  const [step, status, extra] = code.split(":");
  return (
    extra === undefined &&
    steps.has(step) &&
    ["started", "completed", "failed"].includes(status)
  );
}

const launchConfirmationStatuses = [
  "confirmation_baseline_blocked",
  "confirmation_baseline_clear",
  "confirmation_baseline_dialog_present",
  "confirmation_baseline_timeout",
  "confirmation_baseline_cancelled",
  "confirmation_baseline_query_failed",
  "confirmation_confirmed",
  "confirmation_absent",
  "confirmation_unexpected",
  "confirmation_unavailable",
  "confirmation_press_unknown",
];
const accessibilityObservations = new Set([
  "ax_target_missing",
  "ax_target_ambiguous",
  "ax_target_disabled",
  "ax_window_unavailable",
  "ax_value_mismatch",
  "ax_unavailable",
]);
const statuses = new Set([
  ...accessibilityObservations,
  ...launchConfirmationStatuses,
  "started",
  "completed",
  "queued",
  "acquired",
  "released",
  "timeout",
  "cancelled",
  "nonzero",
  "failed",
  "exited_zero",
  "exited_nonzero",
  "dialog_observed",
  "associated_dialog_observed",
  "dialog_not_observed",
  "query_unavailable",
  "query_process_unavailable",
  "query_window_collection_unavailable",
  "query_window_attributes_unavailable",
  "query_element_collection_unavailable",
  "query_element_attributes_unavailable",
  "query_limit_unavailable",
  "query_serialization_unavailable",
  "query_execution_unavailable",
  "observation_unavailable",
]);
const launchObservations = new Set([
  ...launchConfirmationStatuses,
  "exited_zero",
  "exited_nonzero",
  "dialog_observed",
  "associated_dialog_observed",
  "dialog_not_observed",
  "query_unavailable",
  "query_process_unavailable",
  "query_window_collection_unavailable",
  "query_window_attributes_unavailable",
  "query_element_collection_unavailable",
  "query_element_attributes_unavailable",
  "query_limit_unavailable",
  "query_serialization_unavailable",
  "query_execution_unavailable",
  "observation_unavailable",
]);

export function validateQualificationProgress(event) {
  assert(
    event &&
      Object.keys(event)
        .sort((a, b) => (a < b ? -1 : a > b ? 1 : 0))
        .join() === "command,elapsedMs,phase,status",
    "Invalid qualification progress",
  );
  assert(
    phases.has(event.phase) &&
      commands.has(event.command) &&
      (event.command === "updater" || event.command === "upgrade_step"
        ? event.phase === "update" &&
          typeof event.status === "string" &&
          (event.command === "updater"
            ? isUpdaterObservation(event.status)
            : isStepObservation(event.status, upgradeSteps))
        : event.command === "journey_step"
          ? ["journeys", "update"].includes(event.phase) &&
            typeof event.status === "string" &&
            isStepObservation(event.status, journeySteps)
          : statuses.has(event.status)) &&
      Number.isSafeInteger(event.elapsedMs) &&
      event.elapsedMs >= 0 &&
      event.elapsedMs <= 24 * 60 * 60 * 1000,
    "Invalid qualification progress",
  );
  assert(
    event.phase === "desktop"
      ? event.command === "none" &&
          ["queued", "acquired", "released"].includes(event.status)
      : !["queued", "acquired", "released"].includes(event.status),
    "Invalid qualification progress",
  );
  assert(
    !launchObservations.has(event.status) || event.command === "launch",
    "Invalid launch observation",
  );
  assert(
    !accessibilityObservations.has(event.status) ||
      (event.command === "accessibility" &&
        ["journeys", "update"].includes(event.phase)),
    "Invalid accessibility observation",
  );
  return event;
}

function checkedFile(path, flags) {
  const fd = openSync(
    path,
    flags | constants.O_NOFOLLOW | constants.O_NONBLOCK,
    0o600,
  );
  try {
    checkFile(fd, path);
    return fd;
  } catch (error) {
    closeSync(fd);
    throw error;
  }
}
function checkFile(fd, path) {
  const stat = fstatSync(fd);
  const entry = lstatSync(path);
  assert(
    stat.isFile() &&
      stat.nlink === 1 &&
      stat.uid === process.getuid() &&
      (stat.mode & 0o777) === 0o600 &&
      stat.size <= maxBytes &&
      !entry.isSymbolicLink() &&
      entry.dev === stat.dev &&
      entry.ino === stat.ino,
    "Unsafe qualification progress file",
  );
  return stat;
}

export function createQualificationProgressFile(path) {
  const fd = checkedFile(
    path,
    constants.O_WRONLY | constants.O_CREAT | constants.O_EXCL,
  );
  closeSync(fd);
}

function workerProgressFile(path) {
  const file = resolve(path);
  const directory = dirname(file);
  const name = basename(directory);
  const root = realpathSync(tmpdir());
  assert(
    basename(file) === "progress.jsonl" &&
      /^situate-qualification-progress-[a-zA-Z0-9]{6}$/u.test(name) &&
      realpathSync(dirname(directory)) === root,
    "Invalid qualification progress path",
  );
  const parent = join(root, name);
  const stat = lstatSync(parent);
  assert(
    stat.isDirectory() &&
      stat.uid === process.getuid() &&
      (stat.mode & 0o777) === 0o700,
    "Unsafe qualification progress directory",
  );
  return join(parent, "progress.jsonl");
}

export function qualificationProgressWriter(path) {
  closeSync(checkedFile(workerProgressFile(path), constants.O_RDONLY));
  const started = performance.now();
  let count = 0;
  return (
    phase,
    status,
    command = "none",
    elapsedMs = Math.round(performance.now() - started),
  ) => {
    const event = validateQualificationProgress({
      phase,
      status,
      command,
      elapsedMs,
    });
    const line = `${JSON.stringify(event)}\n`;
    assert(++count <= maxEvents, "Qualification progress event limit exceeded");
    const fd = checkedFile(
      workerProgressFile(path),
      constants.O_WRONLY | constants.O_APPEND,
    );
    try {
      assert(
        fstatSync(fd).size + Buffer.byteLength(line) <= maxBytes,
        "Qualification progress byte limit exceeded",
      );
      writeSync(fd, line);
    } finally {
      closeSync(fd);
    }
  };
}

export function observeQualificationProgress(
  path,
  { output = process.stderr, intervalMs = 100 } = {},
) {
  const fd = checkedFile(path, constants.O_RDONLY);
  const started = performance.now();
  let offset = 0;
  let pending = "";
  let count = 0;
  let last;
  let lastPhase;
  let lastCommand;
  let failure;
  let invalid = false;
  const poll = () => {
    if (invalid) return;
    try {
      const stat = checkFile(fd, path);
      assert(stat.size >= offset, "Qualification progress was truncated");
      const buffer = Buffer.alloc(stat.size - offset);
      offset += readSync(fd, buffer, 0, buffer.length, offset);
      pending += buffer.toString("utf8");
      assert(pending.length <= maxBytes, "Qualification progress overflow");
      const lines = pending.split("\n");
      pending = lines.pop();
      for (const line of lines) {
        assert(
          ++count <= maxEvents && line.length <= 256,
          "Qualification progress overflow",
        );
        const event = validateQualificationProgress(JSON.parse(line));
        last = event;
        if (event.phase !== "desktop" && event.command === "none")
          lastPhase = event;
        if (event.command !== "none") lastCommand = event;
        // A failed accessibility poll can succeed on the next read.
        if (
          failure?.command === "accessibility" &&
          failure.status === "nonzero" &&
          event.phase === failure.phase &&
          event.command === "accessibility" &&
          event.status === "completed"
        )
          failure = undefined;
        if (
          (["journey_step", "upgrade_step"].includes(event.command) &&
            event.status.endsWith(":failed") &&
            !["journey_step", "upgrade_step"].includes(failure?.command)) ||
          (["timeout", "cancelled", "nonzero", "failed"].includes(
            event.status,
          ) &&
            (!failure ||
              (failure.command === "none" && event.command !== "none")))
        )
          failure = event;
        output.write(`Qualification progress ${JSON.stringify(event)}\n`);
      }
    } catch {
      invalid = true;
      output.write("Qualification progress protocol invalid\n");
    }
  };
  const timer = setInterval(poll, intervalMs);
  timer.unref();
  return {
    poll,
    summary(status) {
      assert(
        ["timeout", "cancelled", "failed"].includes(status),
        "Invalid qualification failure status",
      );
      poll();
      const summary = {
        status,
        elapsedMs: Math.round(performance.now() - started),
        last: last ?? null,
        phase: lastPhase ?? null,
        command: lastCommand ?? null,
        failure: failure ?? null,
        invalid,
      };
      output.write(`Qualification failure ${JSON.stringify(summary)}\n`);
      return summary;
    },
    close() {
      clearInterval(timer);
      poll();
      closeSync(fd);
      assert(
        !invalid && pending === "",
        "Invalid qualification progress protocol",
      );
    },
  };
}

export function qualificationProgressReporter(progress) {
  const failures = [];
  return {
    emit(...args) {
      try {
        progress(...args);
      } catch (error) {
        if (failures.length < 16 && !failures.includes(error))
          failures.push(error);
      }
    },
    check(primary, secondary = []) {
      const errors = [
        ...new Set([...(primary ? [primary] : []), ...secondary, ...failures]),
      ];
      if (errors.length > 1)
        throw new AggregateError(
          errors,
          "Qualification failed with additional errors",
          { cause: primary ?? errors[0] },
        );
      if (errors.length === 1) throw errors[0];
    },
  };
}

export async function qualificationPhase(progress, phase, action, signal) {
  const reporter = qualificationProgressReporter(progress);
  reporter.emit(phase, "started");
  let result;
  let failure;
  try {
    signal?.throwIfAborted();
    result = await action();
    signal?.throwIfAborted();
    reporter.emit(phase, "completed");
  } catch (error) {
    failure = error;
    reporter.emit(phase, signal?.aborted ? "cancelled" : "failed");
  }
  reporter.check(failure);
  return result;
}
