import { afterEach, expect, it, vi } from "vitest";
import { createSceneClock, musicMuted, prepareSceneAudio } from "./scene-audio";

afterEach(() => {
  musicMuted.value = false;
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

function audio() {
  const sources: {
    connect: ReturnType<typeof vi.fn>;
    start: ReturnType<typeof vi.fn>;
    stop: ReturnType<typeof vi.fn>;
  }[] = [];
  const output = {
    gain: { value: 1, setTargetAtTime: vi.fn() },
    connect: vi.fn(),
  };
  const context = {
    createGain: () => output,
    currentTime: 0,
    state: "running",
    resume: vi.fn().mockResolvedValue(undefined),
    close: vi.fn().mockResolvedValue(undefined),
    decodeAudioData: vi.fn().mockResolvedValue({ duration: 10.6 }),
    createBufferSource() {
      const node = {
        start: vi.fn(),
        stop: vi.fn(),
        connect: vi.fn(),
        disconnect: vi.fn(),
      };
      sources.push(node);
      return node;
    },
  };
  vi.stubGlobal(
    "AudioContext",
    class {
      constructor() {
        return context;
      }
    },
  );
  const fetch = vi.fn().mockResolvedValue({
    ok: true,
    arrayBuffer: async () => new ArrayBuffer(0),
  });
  vi.stubGlobal("fetch", fetch);
  vi.stubGlobal("matchMedia", () => ({ matches: false }));
  return { context, sources, fetch, output };
}

it("primes once, starts at zero and resumes the same score at the visible frame", async () => {
  const { context, sources, fetch } = audio();
  prepareSceneAudio("opening");
  expect(context.resume).toHaveBeenCalledOnce();
  const clock = createSceneClock("opening");
  expect(clock.advance(100, 0)).toBe(0);
  await vi.waitFor(() =>
    expect(context.decodeAudioData).toHaveBeenCalledOnce(),
  );
  expect(clock.advance(140, 0)).toBe(0);
  expect(sources[0]!.start).toHaveBeenCalledWith(0, 0);
  context.currentTime = 7.75;
  expect(clock.advance(7890, 0)).toBe(7750);
  expect(sources).toHaveLength(1);
  clock.pause();
  expect(sources[0]!.stop).toHaveBeenCalledOnce();
  context.currentTime = 80;
  expect(clock.advance(80_000, 7750)).toBe(7750);
  expect(sources[1]!.start).toHaveBeenCalledWith(0, 7.75);
  expect(fetch).toHaveBeenCalledOnce();
  clock.dispose();
  expect(sources[1]!.stop).toHaveBeenCalledOnce();
  expect(context.close).toHaveBeenCalledOnce();
});

it("mutes without restarting and stays silent from the first sample of the finale", async () => {
  const opening = audio();
  const clock = createSceneClock("opening");
  clock.advance(0, 0);
  await vi.waitFor(() =>
    expect(opening.context.decodeAudioData).toHaveBeenCalledOnce(),
  );
  clock.advance(50, 0);
  expect(opening.sources[0]!.connect).toHaveBeenCalledWith(opening.output);
  expect(opening.output.gain.value).toBe(1);
  musicMuted.value = true;
  expect(opening.output.gain.setTargetAtTime).toHaveBeenCalledWith(
    0,
    0,
    expect.any(Number),
  );
  expect(opening.sources[0]!.stop).not.toHaveBeenCalled();
  clock.dispose();

  const closing = audio();
  prepareSceneAudio("closing");
  const finale = createSceneClock("closing");
  expect(closing.output.gain.value).toBe(0);
  musicMuted.value = false;
  expect(closing.output.gain.setTargetAtTime).toHaveBeenCalledWith(
    1,
    0,
    expect.any(Number),
  );
  expect(opening.output.gain.setTargetAtTime).toHaveBeenCalledOnce();
  finale.dispose();
});

it("never plays a late download after skipping, even if the request ignores abort", async () => {
  const { context, sources, fetch } = audio();
  const clock = createSceneClock("closing");
  clock.advance(0, 0);
  clock.dispose();
  expect(fetch.mock.calls[0]![1].signal.aborted).toBe(true);
  await Promise.resolve();
  expect(sources).toHaveLength(0);
  expect(context.close).toHaveBeenCalledOnce();
});

it("keeps the visual clock moving if audio is blocked or unavailable", async () => {
  const { context, sources } = audio();
  context.state = "suspended";
  const clock = createSceneClock("closing");
  clock.advance(0, 0);
  clock.advance(300, 0);
  expect(clock.advance(900, 0)).toBe(600);
  expect(sources).toHaveLength(0);
  clock.dispose();
});

it("skips preparation with reduced motion and releases an unused score after failed setup", () => {
  vi.useFakeTimers();
  const { fetch, context } = audio();
  vi.stubGlobal("matchMedia", () => ({ matches: true }));
  prepareSceneAudio("opening");
  expect(fetch).not.toHaveBeenCalled();
  vi.stubGlobal("matchMedia", () => ({ matches: false }));
  prepareSceneAudio("closing");
  vi.advanceTimersByTime(10_000);
  expect(context.close).toHaveBeenCalledOnce();
});
