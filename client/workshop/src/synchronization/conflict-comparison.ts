import { fileDiff } from "../plugins/assignment-diff";
import type { SyncConflict } from "./conflicts";

export type ComparisonLine = {
  local?: string;
  remote?: string;
  changed: boolean;
};
type ComparisonPart = {
  start: number;
  lines: ComparisonLine[];
  fold: boolean;
};

const contextLines = 3;
const minimumFold = 4;

function source(lines: string[]) {
  return lines.length ? `${lines.join("\n")}\n` : "";
}

export function compareConflictText(versions: SyncConflict["versions"]) {
  const diff = fileDiff(source(versions.local), source(versions.remote));
  const lines: ComparisonLine[] = [];
  let local: string[] = [];
  let remote: string[] = [];
  let changes = 0;
  function flushChange() {
    if (!local.length && !remote.length) return;
    changes++;
    for (let index = 0; index < Math.max(local.length, remote.length); index++)
      lines.push({ local: local[index], remote: remote[index], changed: true });
    local = [];
    remote = [];
  }
  for (const row of diff.rows) {
    if (row.kind === "removed") local.push(row.text);
    else if (row.kind === "added") remote.push(row.text);
    else {
      flushChange();
      lines.push({ local: row.text, remote: row.text, changed: false });
    }
  }
  flushChange();

  const parts: ComparisonPart[] = [];
  function add(start: number, end: number, fold = false) {
    if (start < end)
      parts.push({ start, lines: lines.slice(start, end), fold });
  }
  for (let start = 0; start < lines.length;) {
    const changed = lines[start]!.changed;
    let end = start + 1;
    while (end < lines.length && lines[end]!.changed === changed) end++;
    const foldStart = start === 0 ? start : start + contextLines;
    const foldEnd = end === lines.length ? end : end - contextLines;
    if (!changed && changes && foldEnd - foldStart >= minimumFold) {
      add(start, foldStart);
      add(foldStart, foldEnd, true);
      add(foldEnd, end);
    } else add(start, end);
    start = end;
  }
  return { parts, changes };
}
