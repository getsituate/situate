import type { BendPose } from "./bend-performance";

export const durationMs = 10_600;
export const logoStartMs = 7_200;
export const holdStartsMs = logoStartMs + 2_300;

export function smoothStep(value: number) {
  const p = clamp(value);
  return p * p * (3 - 2 * p);
}

const clamp = (value: number) => Math.max(0, Math.min(1, value));
const progress = (t: number, start: number, end: number) =>
  clamp((t - start) / (end - start));
const smooth = (v: number) => v * v * v * (v * (v * 6 - 15) + 10);
const ease = (t: number, start: number, end: number) =>
  smooth(progress(t, start, end));
const windowed = (
  t: number,
  start: number,
  inEnd: number,
  out: number,
  end: number,
) => ease(t, start, inEnd) * (1 - ease(t, out, end));

/** All channels are absolute; the held ending has no residual periodic motion. */
export function frameAt(timeMs: number) {
  const t = Number.isNaN(timeMs)
    ? 0
    : Math.max(0, Math.min(durationMs, timeMs));
  const accent = (a: number, b: number) =>
    Math.sin(Math.PI * progress(t, a, b)) ** 2;
  const logoFrame = ((t - logoStartMs) * 60) / 1000;
  const open = ease(t, 235, 898);
  const resolve = ease(t, 6460, 7460);
  const greet = windowed(t, 360, 760, 2190, 2720);
  const show = windowed(t, 2530, 3160, 6680, 7320);
  const wave = Math.sin(progress(t, 593, 2393) * Math.PI * 4) * 1.46;
  const actor: BendPose = {
    wave: greet,
    wavePhase: wave,
    present: show * 0.83,
    lean:
      -4.5 * accent(330, 1060) +
      2.2 * accent(1020, 1530) -
      2.4 * accent(2570, 3830) +
      2.55 * accent(3750, 5350),
    bob: 2 * accent(750, 990) - 2 * greet,
    gazeX:
      -0.95 * windowed(t, 2430, 2810, 3440, 3960) +
      0.97 * windowed(t, 3540, 3950, 4970, 5550),
    gazeY: -0.42 * accent(340, 1030) - 0.81 * accent(4370, 5470),
    mouth: 0.43 * windowed(t, 395, 603, 887, 1140) + 0.26 * accent(4510, 5290),
    blink: windowed(t, 2250, 2310, 2360, 2460),
    wink: 0.78 * windowed(t, 6610, 6690, 6790, 6890),
  };
  return {
    time: t,
    open,
    resolve,
    actor,
    camera:
      1.28 +
      0.079 * accent(0, 389) -
      0.2 * ease(t, 318, 981) -
      0.08 * ease(t, 2250, 3150) +
      0.028 * accent(4840, 6220),
    wingTravel: -169 + 599 * open + 28 * accent(718, 1065) + 800 * resolve,
    wingRotate: 12 * open + 18 * resolve,
    ribbon: ease(t, 2390, 4770),
    ribbonExit: ease(t, 6540, 7450),
    book: ease(t, 2820, 3300),
    bookOpen: ease(t, 3120, 3610),
    card: ease(t, 3710, 4180),
    document: ease(t, 4620, 5080),
    leaf: ease(t, 5480, 5950),
    foreground: windowed(t, 5130, 5980, 6500, 7400),
    title: ease(t, 852, 1300) * (1 - ease(t, 6360, 6910)),
    titleY: 30 * (1 - ease(t, 852, 1300)) - 20 * ease(t, 6360, 6910),
    finalTitle: smoothStep((logoFrame - 101) / 23),
    logoFrame,
    collectionY: 28 * resolve,
    hop: -43 * accent(383, 863) + 6 * accent(815, 1040),
    shadow: 1 - 0.23 * accent(383, 863),
    bookLift: -14 * accent(3110, 3550),
    cardLift: -16 * accent(3990, 4400),
    pageLift: -12 * accent(4860, 5310) + 18 * (1 - ease(t, 6460, 7400)),
    pageRight: 45 * (1 - ease(t, 6460, 7400)),
  };
}
export type WelcomeFrame = ReturnType<typeof frameAt>;
