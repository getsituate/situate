const syncCloud =
  "M6.75 19a4.25 4.25 0 0 1-.55-8.46 5.9 5.9 0 0 1 11.34-1.1A4.8 4.8 0 0 1 17.25 19Z";

export const icons = {
  "sync-cloud": syncCloud,
  "sync-transfer": `${syncCloud}M9 13.5h6m-2-2 2 2-2 2`,
  "sync-attention": `${syncCloud}M12 11.5v2.5m0 2v.1`,
  menu: "M4 6h16M4 12h16M4 18h16",
  search: "M16 10a6 6 0 1 1-12 0 6 6 0 0 1 12 0Zm-1 5 5 5",
  computer:
    "M5 4h14a2 2 0 0 1 2 2v9a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V6a2 2 0 0 1 2-2Zm7 13v3m-4 0h8",
  smartphone:
    "M8 2.5h8a2 2 0 0 1 2 2v15a2 2 0 0 1-2 2H8a2 2 0 0 1-2-2v-15a2 2 0 0 1 2-2Zm2.5 16h3",
  tablet:
    "M5.5 3h13a2 2 0 0 1 2 2v14a2 2 0 0 1-2 2h-13a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2ZM10 18h4",
  keyboard:
    "M4 6h16a1 1 0 0 1 1 1v10a1 1 0 0 1-1 1H4a1 1 0 0 1-1-1V7a1 1 0 0 1 1-1Zm3 4h1m3 0h1m3 0h1m-9 4h10",
  account: "M16 8a4 4 0 1 1-8 0 4 4 0 0 1 8 0ZM4 20a8 6 0 0 1 16 0",
  globe:
    "M21 12a9 9 0 1 1-18 0 9 9 0 0 1 18 0ZM3 12h18M12 3c3 3 4 6 4 9s-1 6-4 9c-3-3-4-6-4-9s1-6 4-9Z",
  history: "M3 11a9 9 0 1 1 2 7M3 4v7h7m2-4v5l3 2",
  archive: "M4 8v12h16V8M3 3h18v5H3zm6 5h6",
  more: "M6 12a1 1 0 1 1-2 0 1 1 0 0 1 2 0Zm7 0a1 1 0 1 1-2 0 1 1 0 0 1 2 0Zm7 0a1 1 0 1 1-2 0 1 1 0 0 1 2 0Z",
  appearance: "M12 3a9 9 0 1 0 0 18 9 9 0 0 0 0-18Z",
  sparkle: "M12 3Q13 11 21 12Q13 13 12 21Q11 13 3 12Q11 11 12 3Z",
  volume: "M3 9h4l5-4v14l-5-4H3zM16 9a5 5 0 0 1 0 6M19 6a9 9 0 0 1 0 12",
  updates: "M20 10a8 8 0 0 0-13-4L4 9m0-5v5h5M4 14a8 8 0 0 0 13 4l3-3m-5 0h5v5",
  sun: "M16 12a4 4 0 1 1-8 0 4 4 0 0 1 8 0ZM12 2v2m0 16v2M2 12h2m16 0h2M5 5l1 1m12 12 1 1M5 19l1-1M18 6l1-1",
  info: "M12 3a9 9 0 1 0 0 18 9 9 0 0 0 0-18Zm0 8v6m0-10v.5",
  issue: "M12 3a9 9 0 1 0 0 18 9 9 0 0 0 0-18Zm0 5v5m0 3v.5",
  shield: "M12 22s8-4 8-11V5l-8-3-8 3v6c0 7 8 11 8 11Z",
  key: "M15.5 3a5.5 5.5 0 0 0-5.2 7.3L3 17.6V21h3.4l1.8-1.8v-2.4h2.4l2.1-2.1A5.5 5.5 0 1 0 15.5 3ZM16 8h.1",
  activity: "M3 12h4l3-7 4 14 3-7h4",
  folder:
    "M3 7a2 2 0 0 1 2-2h5l2 3h7a2 2 0 0 1 2 2v9a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z",
  workspace:
    "M6 4h7a3 3 0 0 1 3 3v7a3 3 0 0 1-3 3H6a3 3 0 0 1-3-3V7a3 3 0 0 1 3-3ZM8 20h10a3 3 0 0 0 3-3V8",
  collapse:
    "M6 4h12a3 3 0 0 1 3 3v10a3 3 0 0 1-3 3H6a3 3 0 0 1-3-3V7a3 3 0 0 1 3-3ZM9 4v16m7-11-3 3 3 3",
  chevron: "m6 9 6 6 6-6",
  calendar:
    "M6 5h12a3 3 0 0 1 3 3v10a3 3 0 0 1-3 3H6a3 3 0 0 1-3-3V8a3 3 0 0 1 3-3ZM7 3v4m10-4v4M3 10h18m-13 5h2m4 0h2",
  tasks:
    "M8 3h8a5 5 0 0 1 5 5v8a5 5 0 0 1-5 5H8a5 5 0 0 1-5-5V8a5 5 0 0 1 5-5Zm-1 9 3 3 7-7",
  notes:
    "M14 3H6a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V9zm0 0v6h6M8 13h8m-8 4h5",
  "book-open":
    "M12 6.5C9.5 4.5 6.3 4 3 5.2v13.6c3.3-1.2 6.5-.7 9 1.3 2.5-2 5.7-2.5 9-1.3V5.2c-3.3-1.2-6.5-.7-9 1.3Zm0 0v13.6",
  code: "m8 6-6 6 6 6m8-12 6 6-6 6m-2-15-4 18",
  plus: "M12 5v14M5 12h14",
  check: "m5 12 4 4L19 6",
  pin: "m9 3 6 0-1 6 4 4v2H6v-2l4-4-1-6Zm3 12v6",
  chat: "M5 4h14a2 2 0 0 1 2 2v10a2 2 0 0 1-2 2H9l-6 3V6a2 2 0 0 1 2-2ZM8 9h8m-8 4h5",
  split:
    "M6 4h12a3 3 0 0 1 3 3v10a3 3 0 0 1-3 3H6a3 3 0 0 1-3-3V7a3 3 0 0 1 3-3Zm6 0v16",
  external:
    "M12 5H6a2 2 0 0 0-2 2v11a2 2 0 0 0 2 2h11a2 2 0 0 0 2-2v-6M15 4h5v5m0-5-9 9",
  close: "m6 6 12 12M18 6 6 18",
  back: "m14 6-6 6 6 6",
  forward: "m10 6 6 6-6 6",
  expand: "M8 3H3v5m13-5h5v5M3 16v5h5m13-5v5h-5",
  restore: "M3 8h5V3m8 0v5h5M3 16h5v5m8 0v-5h5",
  grip: "M9 5v1m6-1v1M9 11v1m6-1v1M9 17v1m6-1v1",
  mic: "M12 2a3 3 0 0 1 3 3v6a3 3 0 0 1-6 0V5a3 3 0 0 1 3-3ZM5 10v2a7 7 0 0 0 14 0v-2m-7 9v3m-4 0h8",
  attach:
    "m8 12 7-7a4 4 0 0 1 6 6L11 21a6 6 0 0 1-8-8L13 3m-7 12 9-9a1.5 1.5 0 0 1 2 2l-9 9",
  arrow: "M12 19V5m-6 6 6-6 6 6",
  plugins: "M5 14V8h14v6a7 7 0 0 1-14 0ZM8 3v5m8-5v5m-4 13v2",
  settings:
    "M4 7h2m6 0h8M4 17h8m6 0h2M12 7a3 3 0 1 1-6 0 3 3 0 0 1 6 0Zm6 10a3 3 0 1 1-6 0 3 3 0 0 1 6 0Z",
} as const;

export type IconName = keyof typeof icons;

export function isIconName(value: unknown): value is IconName {
  return typeof value === "string" && Object.hasOwn(icons, value);
}
