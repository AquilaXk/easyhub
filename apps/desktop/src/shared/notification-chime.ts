// Zero-asset sine-wave notification chime synthesis: runs in any Web Audio context
// (renderer or notification panel) and exposes note schedules shared with PCM WAV fallback.

export type NotificationChimeTone = 'ok' | 'error';

export interface NotificationChimeNote {
  readonly frequencyHz: number;
  readonly startSec: number;
  readonly durationSec: number;
  readonly peakGain: number;
}

// WHY: Warm two-note ascending major third (C6 -> E6) cuts through ambient audio without startling.
const BASE_CHIME_NOTES: ReadonlyArray<{ frequencyHz: number; startSec: number; durationSec: number; gain: number }> = [
  { frequencyHz: 1046.5, startSec: 0, durationSec: 0.16, gain: 0.18 },
  { frequencyHz: 1318.51, startSec: 0.11, durationSec: 0.24, gain: 0.15 },
];

// WHY: Failure chimes drop one octave (0.5x frequency) and soften gain so errors sound distinct without harshness.
const ERROR_PITCH_SCALE = 0.5;
const ERROR_GAIN_SCALE = 0.65;
// WHY: Short fade-in avoids oscillator click artifacts on Web Audio and PCM output.
const ATTACK_SEC = 0.012;
// WHY: Floor gain required for Web Audio exponentialRampToValueAtTime (cannot ramp to 0).
const MIN_EXPONENTIAL_GAIN = 0.0001;
// WHY: Extra tail before closing AudioContext so the final decay finishes cleanly.
const CONTEXT_CLOSE_PADDING_MS = 80;

const ERROR_TEXT_PATTERN =
  /\b(error|failed|failure|crashed|denied|refused|rejected|timed out|timeout|disconnected|lost)\b/i;

export function clampChimeVolume(volume: number | undefined): number {
  if (typeof volume !== 'number' || !Number.isFinite(volume)) return 100;
  return Math.max(0, Math.min(100, Math.round(volume)));
}

/** Classifies notification text into an ok or error chime tone when no explicit tone is provided. */
export function classifyNotificationTone(content: { title: string; body: string }): NotificationChimeTone {
  return ERROR_TEXT_PATTERN.test(`${content.title} ${content.body}`) ? 'error' : 'ok';
}

/** Builds the deterministic sine-wave note schedule for ok (`1x`) or error (`0.5x` octave drop + reduced gain). */
export function buildChimeNotes(options: { ok?: boolean; volume?: number } = {}): readonly NotificationChimeNote[] {
  const volume = clampChimeVolume(options.volume);
  if (volume === 0) return [];
  const ok = options.ok !== false;
  const pitchScale = ok ? 1 : ERROR_PITCH_SCALE;
  const gainScale = (volume / 100) * (ok ? 1 : ERROR_GAIN_SCALE);
  return BASE_CHIME_NOTES.map((note) => ({
    frequencyHz: Number((note.frequencyHz * pitchScale).toFixed(2)),
    startSec: note.startSec,
    durationSec: note.durationSec,
    peakGain: Number((note.gain * gainScale).toFixed(5)),
  }));
}

export interface AudioParamLike {
  setValueAtTime(value: number, startTime: number): unknown;
  linearRampToValueAtTime(value: number, endTime: number): unknown;
  exponentialRampToValueAtTime(value: number, endTime: number): unknown;
}

export interface OscillatorNodeLike {
  type: OscillatorType;
  frequency: { setValueAtTime(value: number, startTime: number): unknown };
  connect(destination: unknown): unknown;
  start(when?: number): unknown;
  stop(when?: number): unknown;
}

export interface GainNodeLike {
  gain: AudioParamLike;
  connect(destination: unknown): unknown;
}

export interface AudioContextLike {
  currentTime: number;
  state?: string;
  destination: unknown;
  createOscillator(): OscillatorNodeLike;
  createGain(): GainNodeLike;
  resume?(): Promise<void>;
  close?(): Promise<void>;
}

function defaultCreateAudioContext(): AudioContextLike | null {
  const scope = globalThis as typeof globalThis & {
    AudioContext?: new () => AudioContextLike;
    webkitAudioContext?: new () => AudioContextLike;
  };
  const Ctor = scope.AudioContext ?? scope.webkitAudioContext;
  if (typeof Ctor !== 'function') return null;
  try {
    return new Ctor();
  } catch {
    return null;
  }
}

export type WebAudioChimeResult = 'played' | 'suppressed:volume-muted' | 'unsupported';

/** Plays the zero-asset Web Audio sine-wave chime and closes its short-lived AudioContext. */
export async function playWebAudioChime(options: {
  ok?: boolean;
  volume?: number;
  createAudioContext?: () => AudioContextLike | null;
  scheduleClose?: (fn: () => void, ms: number) => void;
} = {}): Promise<WebAudioChimeResult> {
  const notes = buildChimeNotes({ ok: options.ok, volume: options.volume });
  if (notes.length === 0) return 'suppressed:volume-muted';

  const context = (options.createAudioContext ?? defaultCreateAudioContext)();
  if (!context) return 'unsupported';

  try {
    if (context.state === 'suspended' && typeof context.resume === 'function') {
      await context.resume();
    }
    const baseTime = context.currentTime;
    let totalDurationSec = 0;

    for (const note of notes) {
      const oscillator = context.createOscillator();
      const gainNode = context.createGain();
      const start = baseTime + note.startSec;
      const attackEnd = start + Math.min(ATTACK_SEC, note.durationSec * 0.25);
      const end = start + note.durationSec;
      totalDurationSec = Math.max(totalDurationSec, note.startSec + note.durationSec);

      oscillator.type = 'sine';
      oscillator.frequency.setValueAtTime(note.frequencyHz, start);

      gainNode.gain.setValueAtTime(MIN_EXPONENTIAL_GAIN, start);
      gainNode.gain.linearRampToValueAtTime(Math.max(MIN_EXPONENTIAL_GAIN, note.peakGain), attackEnd);
      gainNode.gain.exponentialRampToValueAtTime(MIN_EXPONENTIAL_GAIN, end);

      oscillator.connect(gainNode);
      gainNode.connect(context.destination);

      oscillator.start(start);
      oscillator.stop(end + 0.01);
    }

    const closeAfterMs = Math.ceil(totalDurationSec * 1000) + CONTEXT_CLOSE_PADDING_MS;
    const close = () => {
      void Promise.resolve(context.close?.()).catch(() => undefined);
    };
    if (options.scheduleClose) {
      options.scheduleClose(close, closeAfterMs);
    } else {
      const timer = setTimeout(close, closeAfterMs);
      (timer as { unref?: () => void }).unref?.();
    }
    return 'played';
  } catch {
    void Promise.resolve(context.close?.()).catch(() => undefined);
    return 'unsupported';
  }
}
