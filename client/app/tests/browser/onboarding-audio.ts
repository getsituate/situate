import type { Page } from "./test";

// Observe real decoding and playback without replacing the browser's audio clock.
export async function observeMusic(page: Page) {
  await page.addInitScript(() => {
    const events: number[] = [];
    Reflect.set(window, "musicEvents", events);
    const prototype = AudioBufferSourceNode.prototype;
    const { start, stop } = prototype;
    prototype.start = function (...args) {
      const output: AudioNode = this.context.destination;
      if (!(output instanceof GainNode) || output.gain.value !== 0)
        throw new Error("Expected silent test audio.");
      start.apply(this, args);
      events.push(this.buffer!.duration);
    };
    prototype.stop = function (...args) {
      stop.apply(this, args);
      events.push(0);
    };
  });
  return () =>
    page.evaluate(() => Reflect.get(window, "musicEvents") as number[]);
}
