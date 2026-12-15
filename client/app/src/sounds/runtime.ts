import { reactive } from "vue";
import reply from "./audio/reply.wav?url";
import plugin from "./audio/plugin.wav?url";
import question from "./audio/question.wav?url";
import error from "./audio/error.wav?url";
import start from "./audio/start.wav?url";
import stop from "./audio/stop.wav?url";
import interrupted from "./audio/interrupted.wav?url";

const sources = { reply, plugin, question, error, start, stop, interrupted };
export type Sound = keyof typeof sources;
export type SoundSetting = Sound | "enabled" | "backgroundOnly";

const prefix = "situate.sounds.";
const keys: SoundSetting[] = [
  "enabled",
  "backgroundOnly",
  ...(Object.keys(sources) as Sound[]),
];
function readSettings() {
  const values = {} as Record<SoundSetting, boolean>;
  for (const key of keys) {
    try {
      const stored = localStorage.getItem(prefix + key);
      values[key] =
        stored === null ? key !== "backgroundOnly" : stored === "true";
    } catch {
      values[key] = false;
    }
  }
  return values;
}
export const soundSettings = reactive(readSettings());

export function setSoundSetting(key: SoundSetting, enabled: boolean) {
  localStorage.setItem(prefix + key, String(enabled));
  soundSettings[key] = enabled;
  if (!enabled && (key === "enabled" || key === playing)) silence();
}

let context: AudioContext | undefined;
const buffers = new Map<Sound, Promise<AudioBuffer>>();
let source: AudioBufferSourceNode | undefined;
let playing: Sound | undefined;
let request = 0;
let recording = false;
let lastReply = -Infinity;

function silence() {
  request++;
  source?.stop();
  source = undefined;
  playing = undefined;
}
export function setRecording(active: boolean) {
  if ((active && !recording) || (!active && playing === "start")) silence();
  recording = active;
}

// WebKit needs a user gesture before an asynchronous response can make sound.
function prepare() {
  if (!soundSettings.enabled || typeof AudioContext === "undefined") return;
  try {
    context ??= new AudioContext();
    if (context.state !== "running") return context.resume().catch(() => {});
  } catch {
    // The device may not have an available audio output.
  }
}

function synchronize(event: StorageEvent) {
  if (event.key !== null && !event.key.startsWith(prefix)) return;
  Object.assign(soundSettings, readSettings());
  if (!soundSettings.enabled || (playing && !soundSettings[playing])) silence();
}

export function listenForSounds() {
  const unlock = () => {
    void prepare();
  };
  window.addEventListener("storage", synchronize);
  window.addEventListener("keydown", unlock, true);
  window.addEventListener("click", unlock, true);
  return () => {
    window.removeEventListener("storage", synchronize);
    window.removeEventListener("keydown", unlock, true);
    window.removeEventListener("click", unlock, true);
    silence();
    buffers.clear();
    void context?.close().catch(() => {});
    context = undefined;
    recording = false;
    lastReply = -Infinity;
  };
}

async function buffer(audio: AudioContext, name: Sound) {
  const response = await fetch(sources[name]);
  if (!response.ok) throw new Error();
  return audio.decodeAudioData(await response.arrayBuffer());
}

async function play(name: Sound) {
  const resumed = prepare();
  const audio = context;
  if (!audio) return false;
  silence();
  const id = request;
  playing = name;
  const time = performance.now();
  try {
    let decoded = buffers.get(name);
    if (!decoded) {
      decoded = buffer(audio, name);
      buffers.set(name, decoded);
    }
    const data = await decoded;
    // A cached cue can decode before the audio session resumes after an interruption.
    if (resumed && audio.state !== "running") {
      await Promise.race([
        resumed,
        new Promise<void>((resolve) => {
          setTimeout(resolve, 300);
        }),
      ]);
    }
    if (id !== request) return;
    if (time + 500 < performance.now() || audio.state !== "running")
      return false;
    const node = audio.createBufferSource();
    node.buffer = data;
    node.connect(audio.destination);
    node.onended = () => {
      if (source === node) {
        source = undefined;
        playing = undefined;
      }
    };
    node.start();
    source = node;
    return true;
  } catch {
    buffers.delete(name);
    return false;
  }
}

export function previewSound(name: Sound) {
  if (!soundSettings.enabled || recording) return Promise.resolve(false);
  return play(name);
}

export function dictationSound(name: "start" | "stop" | "interrupted") {
  if (soundSettings.enabled && soundSettings[name]) void play(name);
}

const visibleChats = new Map<object, number>();
export function showChat(chat: object) {
  visibleChats.set(chat, (visibleChats.get(chat) ?? 0) + 1);
  return () => {
    const count = visibleChats.get(chat) ?? 0;
    if (count > 1) visibleChats.set(chat, count - 1);
    else visibleChats.delete(chat);
  };
}

export function chatSound(
  name: "reply" | "plugin" | "question" | "error",
  chat: object,
) {
  if (!soundSettings.enabled || !soundSettings[name] || recording) return;
  if (
    soundSettings.backgroundOnly &&
    visibleChats.has(chat) &&
    document.hasFocus() &&
    !document.hidden
  )
    return;
  const now = performance.now();
  if (name === "reply" && now - lastReply < 650) return;
  lastReply = now;
  void play(name);
}
