import { readDependencies } from "./dependencies.js";
import { morning } from "./morning.js";
import { plan } from "./today.js";

const dayPath = "Radar/Day.json";
const boardPath = "Radar/Board.json";
const notes = ["Architecture sync", "Checkout launch", "One on one"];
const notePaths = notes.map((name) => `Notes/${name}.md`);

async function readRows(files) {
  const available = await files.list({ roots: ["Notes"], extensions: [".md"] });
  const found = available
    .map((entry) => entry.path)
    .filter((path) => notePaths.includes(path));
  return files.readMany([dayPath, ...found]);
}

async function records({ files, dependencies }) {
  const [rows, connected] = await Promise.all([
    readRows(files),
    readDependencies(dependencies),
  ]);
  const byPath = new Map(rows.map((row) => [row.path, row]));
  // Only a single matching statement can supply a draft. Paragraph order
  // changes as Alex edits the notes, and adjacent text may be private.
  function statement(index, pattern) {
    const matches = byPath.get(notePaths[index])?.text.match(pattern);
    return matches?.length === 1
      ? { label: `Notes · ${notes[index]}`, text: matches[0] }
      : null;
  }
  const meetingNotes = byPath
    .get(notePaths[2])
    ?.text.split(/\r?\n\s*\r?\n/)
    .map((part) => part.trim())
    .filter((part) => part && !part.startsWith("#"));
  function meetingNote(index) {
    return meetingNotes?.[index]
      ? { label: `Notes · ${notes[2]}`, text: meetingNotes[index] }
      : null;
  }
  return {
    revisions: JSON.stringify([
      rows.map(({ path, revision }) => [path, revision]),
      connected.revisions,
    ]),
    day: byPath.get(dayPath),
    input: {
      ...connected.input,
      architecture: statement(
        0,
        /^Mobile needs (?:[a-z-]+|\d+) more releases? to switch over\.(?=\s|$)/gm,
      ),
      launch: statement(
        1,
        /^I promised Lisa the checkout API examples by (?:Monday|Tuesday|Wednesday|Thursday|Friday|Saturday|Sunday)(?: morning| afternoon| evening)?(?:, including the timeout case)?\.(?=\s|$)/gm,
      ),
      fallback: statement(
        1,
        /^If staging is unavailable today, the fallback test slot is \w+ at \d\d:\d\d\.(?: I still need access from Nora\.)?(?=\s|$)/gm,
      ),
      manager: meetingNote(0),
      followUp: meetingNote(1),
    },
  };
}

function result(input, day, boardRevision) {
  const state = JSON.parse(day.text);
  return {
    model: morning(input, state),
    revision: day.revision,
    boardRevision,
  };
}

async function checkBoard({ boardRevision }, context) {
  // Read the board first so the next poll catches a refresh during source reads.
  const board = await context.files.read(boardPath);
  if (board.revision === boardRevision) return { unchanged: true };
  const { input, day } = await records(context);
  return result(input, day, board.revision);
}

async function prepareMorning(_, context) {
  return checkBoard({}, context);
}

async function saveDay({ revision, patch }, context) {
  const { files } = context;
  const board = await files.read(boardPath);
  const { input, day } = await records(context);
  if (revision !== day.revision) return { conflict: true };
  const next = { ...JSON.parse(day.text), ...patch };
  const saved = await files.write(
    dayPath,
    JSON.stringify(next, null, 2) + "\n",
    revision,
  );
  if (!saved.change) return { conflict: true };
  const updated = {
    text: saved.change.after,
    revision: saved.change.afterRevision,
  };
  const snapshot = result(input, updated, board.revision);
  if (saved.warning) snapshot.warning = true;
  return snapshot;
}

function prepareBoard(model) {
  const { blocks, deferred } = plan(model);
  const summarize = ({ entry, ...slot }) => ({
    ...slot,
    id: entry?.id,
    title: entry?.title,
    sections: entry?.sections,
  });
  return {
    preparedAt: new Date().toISOString(),
    day: model.day,
    alerts: model.alerts,
    blocks: blocks.map(summarize),
    deferred: deferred.map(summarize),
  };
}

async function refreshBoard(_, context) {
  const { files } = context;
  const previous = await files.read(boardPath);
  const output = JSON.parse(previous.text);
  if (!previous.revision || output?.version !== 1 || !("board" in output))
    throw new Error("Unrecognized format in Radar/Board.json.");

  const { revisions, input, day } = await records(context);
  output.board = prepareBoard(morning(input, JSON.parse(day.text)));
  // A note or provider can change while another dependency is still responding.
  const latest = await records(context);
  if (latest.revisions !== revisions)
    throw new Error("The records changed while preparing the board.");

  const saved = await files.write(
    boardPath,
    JSON.stringify(output, null, 2) + "\n",
    previous.revision,
  );
  if (!saved.change) throw new Error("Could not confirm the board refresh.");
  if (saved.warning)
    throw new Error("Board saved, but history or draft cleanup failed.");
  return { boardRevision: saved.change.afterRevision };
}

export default async function defineService({ scheduling } = {}) {
  const service = {
    exports: { prepareMorning, saveDay, checkBoard, refreshBoard },
  };
  if (scheduling === true) {
    service.schedules = [
      {
        id: "morning-refresh",
        title: "Refresh Engineering Radar",
        description:
          "Prepare the day’s plan and meeting briefs from my accounts, the Engineering Handbook and my notes.",
        rule: { kind: "weekly", time: "08:30", weekdays: [1, 2, 3, 4, 5] },
        catchUp: "latest",
        action: { kind: "export", name: "refreshBoard", args: {} },
      },
    ];
  }
  return service;
}
