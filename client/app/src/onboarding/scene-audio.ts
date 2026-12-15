import { ref, watch } from "vue";
import opening from "./audio/Opening.wav?url";
import closing from "./audio/Closing.wav?url";

export const musicMuted = ref(false);

const scores = { opening, closing };
type Scene = keyof typeof scores;

function loadScore(scene: Scene) {
  if (typeof AudioContext === "undefined") return;
  let context: AudioContext;
  try {
    context = new AudioContext();
  } catch {
    return;
  }
  const output = context.createGain();
  output.gain.value = musicMuted.value ? 0 : 1;
  output.connect(context.destination);
  // A short fade avoids clicks without changing the position in the score.
  const unwatch = watch(
    musicMuted,
    (muted) => {
      output.gain.setTargetAtTime(muted ? 0 : 1, context.currentTime, 0.003);
    },
    { flush: "sync" },
  );
  const controller = new AbortController();
  let buffer: AudioBuffer | undefined;
  let source: AudioBufferSourceNode | undefined;
  let origin = 0;
  let loading = true;

  function pause() {
    source?.stop();
    source?.disconnect();
    source = undefined;
  }
  function dispose() {
    if (controller.signal.aborted) return;
    controller.abort();
    unwatch();
    pause();
    buffer = undefined;
    void context.close().catch(() => {});
  }

  // WebKit may require resume() in the click that precedes async setup.
  void context.resume().catch(dispose);
  void fetch(scores[scene], { signal: controller.signal })
    .then(async (response) => {
      if (!response.ok) return;
      const decoded = await context.decodeAudioData(
        await response.arrayBuffer(),
      );
      if (!controller.signal.aborted) buffer = decoded;
    })
    .catch(dispose)
    .finally(() => {
      loading = false;
    });

  function sync(elapsed: number) {
    if (!buffer || context.state !== "running") return;
    const offset = elapsed / 1000;
    // A device interruption can suspend the audio clock independently of the view.
    if (source && Math.abs(context.currentTime - origin - offset) < 0.08)
      return;
    pause();
    if (offset >= buffer.duration) return;
    source = context.createBufferSource();
    source.buffer = buffer;
    source.connect(output);
    origin = context.currentTime - offset;
    source.start(0, offset);
  }
  return {
    scene,
    pause,
    dispose,
    sync,
    waiting: () => loading || (buffer && context.state !== "running"),
  };
}

let pending: ReturnType<typeof loadScore>;
let expiry: ReturnType<typeof setTimeout> | undefined;

export function prepareSceneAudio(scene: Scene) {
  clearTimeout(expiry);
  pending?.dispose();
  pending = undefined;
  if (window.matchMedia?.("(prefers-reduced-motion: reduce)").matches) return;
  pending = loadScore(scene);
  // A failed workspace write can prevent the destination from ever mounting.
  if (pending)
    expiry = setTimeout(() => {
      pending?.dispose();
      pending = undefined;
    }, 10_000);
}

export function createSceneClock(scene: Scene) {
  let score: ReturnType<typeof loadScore>;
  if (pending?.scene === scene) {
    clearTimeout(expiry);
    score = pending;
    pending = undefined;
  }
  let last: number | undefined;
  let waitStart: number | undefined;
  function advance(now: number, elapsed: number) {
    if (waitStart === undefined) {
      waitStart = now;
      score ??= loadScore(scene);
    }
    // Start on sample zero when possible, but never block setup on audio.
    if (elapsed === 0 && score?.waiting() && now - waitStart < 250) return 0;
    const next = elapsed + Math.max(0, now - (last ?? now));
    last = now;
    score?.sync(next);
    return next;
  }
  function pause() {
    last = undefined;
    score?.pause();
  }
  function dispose() {
    score?.dispose();
    score = undefined;
    waitStart = undefined;
  }
  return { advance, pause, dispose };
}
