export type SyncConflictChoice = "local" | "remote" | "both";
export type SyncConflictSide = Exclude<SyncConflictChoice, "both">;

export type SyncConflict = {
  id: string;
  revision: number;
  name: string;
  context: string;
  kind: "text" | "binary" | "plugin";
  versions: Record<SyncConflictSide, string[]>;
  changedLine?: number;
  separateCopy?: string;
};

export function exampleLongNoteConflict(): SyncConflict {
  const openingTime = "Open the gate at 09:00 on Sundays.";
  const water = "Water the seedling trays on Wednesdays.";
  const compost = "Turn the second compost bay in late April.";
  const soil =
    "Check the soil below the surface before watering. A dry-looking top layer can hide damp soil underneath.";
  const base = "Water at the base of each plant, especially when it’s windy.";
  const changes = new Map([
    [openingTime, ["Open the gate at 10:00 on Sundays."]],
    [water, ["Water the seedling trays on Tuesdays and Fridays."]],
    [
      soil,
      [
        "Push a finger into the soil before you water. Skip any bed that is still damp below the surface.",
      ],
    ],
    [
      base,
      [
        "Use a watering can with a rose so the water doesn’t wash soil away from the seedlings.",
        "Check the trays by the shed separately; they dry faster than the beds.",
      ],
    ],
    [compost, ["Turn the second compost bay in early May."]],
  ]);
  const bedChecks = (round: string) =>
    Array.from({ length: 26 }, (_, index) => [
      `### Bed ${index + 1} · ${round}`,
      "Check labels, clear the path and pull weeds before they set seed.",
      "Leave a note on the shed board if a tool or supply is missing.",
      "",
    ]).flat();
  const local = [
    "# Community garden handbook",
    "",
    "Leave the garden ready for the next person. Write down anything they’ll need to know about a bed, a tool or a delivery.",
    "",
    "## Finding your way around",
    "",
    "The main path runs from the gate past the shed to the picnic table.",
    "The beds nearest the shed are for shared herbs. The numbered beds along the fence belong to individual gardeners.",
    "Keep paths clear of hoses, pots and wheelbarrows.",
    "Use the noticeboard for jobs that everyone can help with.",
    "",
    "## Using the shed",
    "",
    "Hang clean hand tools on their hooks at the end of the session.",
    "Leave the watering cans upside down on the rack to drain.",
    "Keep seed packets in the labelled tins and write the year on any seeds you collect.",
    "Put damaged tools in the tray by the door with a note about what’s wrong.",
    "",
    "## The Sunday work session",
    "",
    openingTime,
    "Put the sign out before you start. It tells visitors they can come in and look around.",
    "Start with a walk around the beds. Pick two or three jobs rather than trying to do everything.",
    "Take a break at the picnic table when the first round of jobs is done.",
    "",
    "## Spring bed checks",
    "",
    ...bedChecks("Spring"),
    "## Watering",
    "",
    water,
    soil,
    base,
    "Use rainwater when the barrels have enough. Leave the lids closed afterwards.",
    "Note which beds still need water on the board inside the shed.",
    "",
    "## Summer bed checks",
    "",
    ...bedChecks("Summer"),
    "## Compost and cuttings",
    "",
    compost,
    "Put fresh cuttings in the first bay and cover them with a thin layer of dry leaves.",
    "Leave the second bay to break down before turning it again.",
    "Remove plant ties and labels before adding anything to the heap.",
    "Keep diseased plants and seeding weeds separate from the compost.",
    "",
    "## Before you leave",
    "",
    "Check that the tap is off and the hose is back on its reel.",
    "Record any unfinished jobs and where you left the materials.",
    "Bring the sign inside and lock the shed and gate.",
  ];
  return {
    id: "garden-handbook",
    revision: 1,
    name: "Community garden handbook.md",
    context: "Notes / Garden",
    kind: "text",
    versions: {
      local,
      remote: local.flatMap((line) => changes.get(line) ?? [line]),
    },
  };
}

export function exampleSyncConflicts(): SyncConflict[] {
  return [
    {
      id: "weekend-plan",
      revision: 1,
      name: "Weekend plan.md",
      context: "Notes / Garden",
      kind: "text",
      versions: {
        local: [
          "# Weekend plan",
          "",
          "Meet at the station, 10:00.",
          "Bring a water bottle.",
        ],
        remote: [
          "# Weekend plan",
          "",
          "Meet at the station, 11:00.",
          "Bring a water bottle.",
        ],
      },
      changedLine: 2,
    },
    {
      id: "field-photos",
      revision: 1,
      name: "Field photos.zip",
      context: "Reference / Garden",
      kind: "binary",
      versions: {
        local: ["18.4 MB"],
        remote: ["21.6 MB"],
      },
      separateCopy: "Field photos (other device).zip",
    },
    {
      id: "reading-list",
      revision: 1,
      name: "Reading list",
      context: "Version 1.4.0",
      kind: "plugin",
      versions: {
        local: ["Sort saved articles by the date they were added."],
        remote: ["Sort saved articles by the author's name."],
      },
    },
  ];
}
