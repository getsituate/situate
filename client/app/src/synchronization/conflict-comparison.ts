import { fileDiff, type DiffRow } from "../plugins/assignment-diff";

type Line = { local?: DiffRow; incoming?: DiffRow; changed: boolean };
export type ComparisonPart = { start: number; lines: Line[]; fold: boolean };

export function compareConflictText(local: string, incoming: string) {
  const diff = fileDiff(local, incoming);
  const lines: Line[] = [];
  let removed: DiffRow[] = [];
  let added: DiffRow[] = [];
  function flush() {
    for (let index = 0; index < Math.max(removed.length, added.length); index++)
      lines.push({
        local: removed[index],
        incoming: added[index],
        changed: true,
      });
    removed = [];
    added = [];
  }
  for (const row of diff.rows) {
    if (row.kind === "removed") removed.push(row);
    else if (row.kind === "added") added.push(row);
    else {
      flush();
      lines.push({ local: row, incoming: row, changed: false });
    }
  }
  flush();

  const parts: ComparisonPart[] = [];
  function add(start: number, end: number, fold = false) {
    if (start < end)
      parts.push({ start, lines: lines.slice(start, end), fold });
  }
  for (let start = 0; start < lines.length;) {
    const changed = lines[start]!.changed;
    let end = start + 1;
    while (end < lines.length && lines[end]!.changed === changed) end++;
    const foldStart = start === 0 ? start : start + 3;
    const foldEnd = end === lines.length ? end : end - 3;
    if (!changed && (diff.added || diff.removed) && foldEnd - foldStart >= 4) {
      add(start, foldStart);
      add(foldStart, foldEnd, true);
      add(foldEnd, end);
    } else add(start, end);
    start = end;
  }
  return parts;
}
