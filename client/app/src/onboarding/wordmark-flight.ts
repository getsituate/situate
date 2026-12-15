import { smoothStep } from "./welcome-timeline";

// Frame numbers and pivots in the 60 fps sonic logo (design/brand/sonic-logo).
const entry = { frame: -9, x: 224, y: -11 };
const landings = [
  { frame: 33, x: 147, y: 6.2, height: 23.5, rotation: 33 },
  { frame: 60, x: 98.6, y: 7.37, height: 26, rotation: -22 },
  { frame: 73, x: 82, y: 8.03, height: 8.1, rotation: 12 },
  { frame: 101, x: 31, y: 6, height: 27.7, rotation: -30 },
];
const arcs = landings.map((end, i) => {
  const start = landings[i - 1] ?? entry;
  function point(q: number) {
    return {
      x: start.x + (end.x - start.x) * q,
      y: start.y + (end.y - start.y) * q - 4 * end.height * q * (1 - q),
    };
  }
  return { start, end, point };
});

export function dotAt(frame: number) {
  const arc = arcs.find(({ end }) => frame < end.frame);
  if (!arc) return { x: 31, y: 6, rotation: 0 };
  const { start, end, point } = arc;
  const q = (frame - start.frame) / (end.frame - start.frame);
  return {
    ...point(q),
    rotation: end.rotation * Math.sin(Math.PI * q) ** 1.25,
  };
}

// Space the dashes by distance, but fade each one as the dot passes it.
// Sample the arc lengths only once, independently of display scale.
export const trail = arcs.flatMap(({ start, end, point }) => {
  const samples = 256;
  const lengths = [0];
  let length = 0;
  let previous = point(0);
  for (let i = 1; i <= samples; i++) {
    const next = point(i / samples);
    length += Math.hypot(next.x - previous.x, next.y - previous.y);
    lengths.push(length);
    previous = next;
  }
  const count = Math.round(length / 5.45);
  function progress(division: number) {
    const distance = (division * length) / count;
    const i = lengths.findIndex((value) => value >= distance);
    const before = lengths[i - 1]!;
    return (i - 1 + (distance - before) / (lengths[i]! - before)) / samples;
  }
  return Array.from({ length: count }, (_, i) => {
    const a = point(progress(i + 0.24));
    const b = point(progress(i + 0.69));
    const q = progress(i + 0.465);
    const pass = start.frame + (end.frame - start.frame) * q;
    const entering = start === entry;
    const peak = entering ? 0.48 * smoothStep((q - 0.26) / 0.62) : 0.76;
    const fade = entering ? pass + 4 : 100 + (pass - 33) * 0.274;
    return {
      path: `M${a.x} ${a.y}L${b.x} ${b.y}`,
      opacity: (frame: number) =>
        peak *
        smoothStep((frame - pass - 0.25) / 2.85) *
        (1 - smoothStep((frame - fade) / 19)),
    };
  });
});
