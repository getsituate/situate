// Keep real decoding and playback timing without sending music to the speakers.
if (typeof window.AudioContext === "function") {
  window.AudioContext = class extends window.AudioContext {
    constructor(...args) {
      super(...args);
      const output = this.createGain();
      output.gain.value = 0;
      output.connect(this.destination);
      Object.defineProperty(this, "destination", { value: output });
    }
  };
}
