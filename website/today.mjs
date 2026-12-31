import { icons } from "../client/packages/ui/src/icons.ts";

export const meetings = [
  {
    id: "launch",
    folder: "website",
    time: "09:00",
    guests: ["maya", "daniel"],
  },
  { id: "catering", folder: "workshop", time: "11:00", guests: ["alex"] },
  { id: "briefing", folder: "portraits", time: "14:30", guests: ["sarah"] },
  { id: "coffee", folder: "book", time: "16:00", guests: ["james"] },
];

export function icon(name) {
  return `<svg class="situate-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="${icons[name]}"/></svg>`;
}

const motifs = {
  launch: `
    <g transform="rotate(-8 44 44)">
      <rect x="10" y="18" width="65" height="48" rx="8" fill="var(--situate-bend-depth)"/>
      <rect x="10" y="14" width="65" height="48" rx="8" fill="var(--situate-violet)"/>
      <path d="M14 26H71V53Q71 58 66 58H19Q14 58 14 53Z" fill="var(--surface)"/>
      <path d="M18 20h.1m6 0h.1m6 0h.1" stroke="var(--surface)" stroke-width="3.5"/>
      <path d="M20 50Q16 38 26 39T30 49Q24 49 32 41T51 34" stroke="var(--situate-violet)" stroke-width="2.5" stroke-dasharray="3 5" fill="none"/>
    </g>
    <path d="M38 31 94 6 79 56 60 41 49 48 50 36Z" fill="var(--situate-tangerine)"/>
    <path d="M38 31 94 6 50 36Z" fill="var(--situate-peach)"/>
    <path d="M50 36 94 6 57 39 49 48Z" fill="var(--situate-ribbon-depth)"/>
    <path d="M49 48 57 39 61 42Z" fill="var(--ink)"/>`,
  catering: `
    <g transform="rotate(6 50 44)">
      <path d="M50 24V15" stroke="var(--ink)" stroke-width="6"/>
      <rect x="41" y="10" width="18" height="7" rx="3.5" fill="var(--ink)"/>
      <path d="M12 58a38 38 0 0 1 76 0Z" fill="var(--situate-tangerine)"/>
      <path d="M66 24Q80 37 77 58H88Q87 34 66 24Z" fill="var(--situate-ribbon-depth)"/>
      <path d="M24 46Q27 36 39 31" fill="none" stroke="var(--situate-note)" stroke-width="6"/>
      <path d="M6 57H94L82 66Q79 68 74 68H26Q21 68 18 66Z" fill="var(--ink)"/>
      <path d="M6 57H94" fill="none" stroke="var(--situate-violet)" stroke-width="6"/>
    </g>
    <path d="M76 11 80 22M93 25 86 31" stroke="var(--situate-ribbon-depth)" stroke-width="4"/>`,
  briefing: `
    <g transform="rotate(-7 50 42)">
      <rect x="17" y="16" width="18" height="8" rx="3" fill="var(--situate-cobalt)"/>
      <path d="M37 24 43 12Q44 10 47 10H67Q70 10 71 13L75 24Z" fill="var(--ink)"/>
      <rect x="8" y="21" width="82" height="48" rx="9" fill="var(--ink)"/>
      <rect x="8" y="21" width="82" height="43" rx="9" fill="var(--situate-sky)"/>
      <rect x="8" y="33" width="19" height="31" rx="5" fill="var(--situate-cobalt)"/>
      <rect x="74" y="27" width="10" height="6" rx="2" fill="var(--surface)"/>
      <circle cx="53" cy="44" r="20" fill="var(--surface)"/>
      <circle cx="53" cy="44" r="15" fill="var(--ink)"/>
      <circle cx="53" cy="44" r="9" fill="var(--situate-cobalt)"/>
      <circle cx="48" cy="39" r="4" fill="var(--surface)"/>
    </g>
    <path d="M81 1Q82 12 93 13Q82 14 81 25Q80 14 69 13Q80 12 81 1Z" fill="var(--situate-tangerine)"/>`,
  coffee: `
    <g transform="rotate(-6 49 60)">
      <rect x="10" y="47" width="78" height="25" rx="5" fill="var(--situate-bend-depth)"/>
      <path d="M19 54H86V67H19Q13 61 19 54Z" fill="var(--surface)"/>
      <path d="M65 58H76V79L70 74 65 79Z" fill="var(--situate-ribbon-depth)"/>
      <rect x="10" y="45" width="79" height="10" rx="4" fill="var(--situate-violet)"/>
    </g>
    <path d="M66 25C91 16 84 44 64 41" fill="none" stroke="var(--situate-ribbon-depth)" stroke-width="6"/>
    <path d="M24 21H70Q70 51 47 51T24 21Z" fill="var(--situate-tangerine)"/>
    <ellipse cx="47" cy="21" rx="23" ry="7" fill="var(--situate-peach)"/>
    <ellipse cx="47" cy="22" rx="18" ry="4" fill="var(--ink)"/>
    <path d="M40 11Q43 8 39 4M51 12C55 8 48 7 52 2" stroke="var(--situate-book-line)" stroke-width="3" fill="none"/>`,
};

export function meetingMotif(id) {
  return `<svg class="day-art" viewBox="0 0 100 80" stroke-linecap="round" aria-hidden="true">${motifs[id]}</svg>`;
}

export function renderToday(text, adaptButton = "") {
  const t = (id) => text(`demo.${id}`);
  const heading = `<div class="day-heading">
    <h3 class="day-title">${icon("calendar")}${t("today")}</h3>
    <span class="day-date">${t("date")}</span>
    ${adaptButton ? `<div class="day-settings"><span data-provider></span><strong class="demo-rule" hidden></strong></div>${adaptButton}` : ""}
  </div>`;
  const event = ({ id, time, guests }) => {
    const people = guests.map((person) => t(`${person}.name`)).join(" · ");
    const topic =
      guests.length > 1 ? t(`${id}.summary`) : t(`${guests[0]}.topic`);
    const promises = guests.map((person) => t(`${person}.promise`)).join(" ");
    const card = `<time>${time}</time>
      <span class="day-card">
        <span class="day-who"><strong>${t(id)}</strong><span>${people}</span></span>
        ${meetingMotif(id)}
        <span class="day-detail" data-detail="topic">${topic}</span>
        ${adaptButton ? `<span class="day-detail" data-detail="promise" hidden>${promises}</span>` : ""}
      </span>`;
    const classes = `day-event day-${id}`;
    return adaptButton
      ? `<button type="button" class="${classes}" data-go="${id}">${card}${icon("forward")}</button>`
      : `<div class="${classes}">${card}</div>`;
  };
  return `${heading}<div class="day-list">${meetings.map(event).join("")}</div>`;
}
