import { icons } from "../client/packages/ui/src/icons.ts";

const weeks = ["may4", "may11", "may18", "may25", "jun1", "jun8"];
const metrics = {
  distance: { goal: 40, totals: [12, 19, 15, 26, 22, 32] },
  ascent: { goal: 1500, totals: [420, 350, 670, 510, 760, 900] },
};

function chart(text, metric) {
  const { goal, totals } = metrics[metric];
  const latest = totals.at(-1);
  const percent = Math.round((100 * latest) / goal);
  const progress = text(`hike.${metric}.progress`)
    .replace("{value}", `<strong>${latest}</strong>`)
    .replace("{goal}", goal.toLocaleString("en-US"));
  const points = totals.map((value, i) => ({
    x: (100 * i) / (weeks.length - 1),
    y: (100 * value) / goal,
    label: text(`hike.${weeks[i]}`),
    value,
  }));
  const path = points.map(({ x, y }) => `${x},${100 - y}`).join(" ");
  return `<div class="hike-chart" id="hike-${metric}">
    <div class="hike-current">
      <div class="hike-ring">
        <svg viewBox="0 0 80 80" aria-hidden="true">
          <circle cx="40" cy="40" r="35"/>
          <circle cx="40" cy="40" r="35" pathLength="100" stroke-dasharray="${percent} 100"/>
        </svg>
        ${percent}%
      </div>
      <div>${text("hike.week")}<div>${progress}</div></div>
    </div>
    <div class="hike-series">
      <svg viewBox="0 0 100 100" preserveAspectRatio="none" aria-hidden="true">
        <defs>
          <linearGradient id="fill-${metric}" x2="0" y2="1">
            <stop stop-color="currentColor" stop-opacity=".26"/>
            <stop offset="1" stop-color="currentColor" stop-opacity=".02"/>
          </linearGradient>
        </defs>
        <polygon points="0,100 ${path} 100,100" fill="url(#fill-${metric})"/>
        <polyline points="${path}" fill="none" stroke="currentColor" stroke-linejoin="round" stroke-width="3" vector-effect="non-scaling-stroke"/>
      </svg>
      <ol aria-label="${text(`hike.${metric}.weeks`)}">
        ${points.map(({ x, y, label, value }) => `<li style="left:${x}%"><span>${label}</span> <b style="bottom:${y}%">${value}</b></li>`).join("")}
      </ol>
    </div>
  </div>`;
}

export function renderHikingDashboard(text) {
  const icon = (name) =>
    `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="${icons[name]}"/></svg>`;
  return `<div class="hike sample-view">
    <div class="hike-cover">
      <img src="/media/illustrations/dolomites.webp" width="1350" height="450" loading="lazy" alt=""/>
      <strong>${text("hike.title")}</strong>
      <span>${icon("calendar")} ${text("hike.trip")}</span>
    </div>
    <div class="hike-data">
      <div class="hike-switch" role="radiogroup" aria-label="${text("hike.metric")}">
        ${Object.keys(metrics)
          .map(
            (metric) =>
              `<label><input class="sr-only" type="radio" name="hike" value="${metric}" aria-controls="hike-${metric}"${metric === "distance" ? " checked" : ""}/><span>${text(`hike.${metric}`)}</span></label>`,
          )
          .join("")}
      </div>
      ${Object.keys(metrics)
        .map((metric) => chart(text, metric))
        .join("")}
    </div>
    <div class="hike-sources">
      <span>${icon("folder")} ${text("hike.tracks")}</span>
      <span>${icon("notes")} ${text("hike.plan")}</span>
    </div>
  </div>`;
}
