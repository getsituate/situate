import { readFile } from "node:fs/promises";
import { pathToFileURL } from "node:url";

export function measurements(log, profile) {
  const lines = log.split(/\r?\n/u);
  const records = (prefix) =>
    lines
      .filter((line) => line.startsWith(prefix))
      .map((line) => JSON.parse(line.slice(prefix.length)));
  const events = records("SITUATE_SMOKE_PROGRESS ");
  const reports = records("SITUATE_NATIVE_SMOKE ");
  const one = (stage) => {
    const found = events.filter((event) => event.stage === stage);
    if (found.length !== 1) throw new Error(`Expected one ${stage} checkpoint`);
    return found[0];
  };
  const value = (metric) => {
    const prefix = `sync-aging-${metric}-`;
    const found = events.filter(({ stage }) => stage.startsWith(prefix));
    if (found.length !== 1)
      throw new Error(`Expected one ${metric} measurement`);
    return JSON.parse(found[0].stage.slice(prefix.length));
  };
  if (
    !lines.includes(
      `Disposable PostgreSQL state verified: --sync-workspace-aging-${profile}`,
    ) ||
    reports.length !== 2 ||
    !reports.every((r) => r.passed === true) ||
    one("aging-history").details.profile !== profile ||
    one("aging-history").details.edits !== (profile === "small" ? 0 : 182500) ||
    one("sync-download-result").details.outcome !== "opened"
  )
    throw new Error(`Incomplete or mismatched ${profile} journey`);
  one("sync-aging-restored-history");
  const interaction = value("interaction");
  const settled = value("settled");
  const polls = value("polls");
  if (
    polls.length !== 3 ||
    interaction.saves.length !== 6 ||
    interaction.handlers.count !== 72 ||
    settled.visible !== "visible"
  )
    throw new Error("Missing foreground samples");
  const rows = {
    "Publisher open to ready":
      one("sync-aging-ready-publisher").elapsedMs -
      one("aging-open-start").elapsedMs,
    "First upload to confirmed publication": value("first-sync"),
    "Download to opened":
      one("sync-download-result").elapsedMs - one("sync-download").elapsedMs,
    "Files to note listed": interaction.tree,
    "Note selection to editable source": interaction.open,
    "Input dispatch p95": interaction.handlers.p95,
    "Input dispatch max": interaction.handlers.max,
    "Frame interval p95": settled.frames.p95,
    "Frame interval max": settled.frames.max,
    "Timer gap max": settled.timers.max,
    "Read request max": interaction.reads.max,
    "Last local read to quiet": settled.tail,
    "Peer sign-in complete to verified catch-up": value("catchup"),
    "Peer blocked to return edit received (includes sign-in)":
      value("roundtrip"),
  };
  for (const [i, ms] of polls.entries()) rows[`No-change check ${i + 1}`] = ms;
  for (const [i, ms] of interaction.saves.entries())
    rows[`Last input to local read ${i + 1}`] = ms;
  if (Object.values(rows).some((n) => !Number.isSafeInteger(n) || n < 0))
    throw new Error("Invalid timing sample");
  return rows;
}

if (
  process.argv[1] &&
  import.meta.url === pathToFileURL(process.argv[1]).href
) {
  const [small, aged] = process.argv.slice(2);
  if (!small || !aged || process.argv.length !== 4)
    throw new Error("Expected the small and five-year smoke logs");
  const baseline = measurements(await readFile(small, "utf8"), "small");
  const intensive = measurements(await readFile(aged, "utf8"), "five-years");
  console.log("Measurement\tSmall (ms)\tFive years (ms)");
  for (const [label, ms] of Object.entries(baseline))
    console.log(`${label}\t${ms}\t${intensive[label]}`);
}
