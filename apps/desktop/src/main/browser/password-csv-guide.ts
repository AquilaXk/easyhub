// Watches the Downloads folder for the password export the person is making in Chrome. A file becomes a candidate
// only when it passes every guard in password-csv-file.ts, was written after the guide started and has stopped
// growing. Chrome localizes the file name, so the name is never part of the decision. The renderer is given an
// opaque token and the file's base name; the path stays here, so the page can never choose which file is read.
import { type FSWatcher, watch } from 'node:fs';
import { randomBytes } from 'node:crypto';
import { basename, join } from 'node:path';
import { inspectPasswordCsvFile, type PasswordCsvFileInfo } from './password-csv-file';

export const GUIDE_WINDOW_MS = 5 * 60_000;
/** Chrome writes the file, then renames it into place; wait for the burst of events to end. */
const DEBOUNCE_MS = 400;
/** A file still growing between two looks is not finished. */
const SETTLE_MS = 300;
const SETTLE_ATTEMPTS = 5;
const MAX_TOKENS = 8;

export type GuideState = 'idle' | 'waiting' | 'found' | 'expired';

export interface GuideCandidate {
  token: string;
  name: string;
}

export interface GuideStatus {
  state: GuideState;
  candidate?: GuideCandidate;
}

export interface WatchHandle {
  close(): void;
}

export interface PasswordCsvGuideOptions {
  directory: string;
  windowMs?: number;
  debounceMs?: number;
  settleMs?: number;
  now?: () => number;
  /** Test seam: the directory watcher, called with each changed base name. */
  watchDirectory?: (directory: string, onChange: (name: string | null) => void) => WatchHandle;
  inspect?: typeof inspectPasswordCsvFile;
}

function watchNonRecursive(directory: string, onChange: (name: string | null) => void): WatchHandle {
  const watcher: FSWatcher = watch(directory, { persistent: false }, (_event, name) =>
    onChange(name ? String(name) : null)
  );
  watcher.on('error', () => watcher.close());
  return watcher;
}

const sleep = (ms: number) => new Promise<void>((resolve) => setTimeout(resolve, ms));

export class PasswordCsvGuide {
  private state: GuideState = 'idle';
  private startedAt = 0;
  private generation = 0;
  private watcher: WatchHandle | undefined;
  private expiry: NodeJS.Timeout | undefined;
  private readonly timers = new Map<string, NodeJS.Timeout>();
  private readonly files = new Map<string, PasswordCsvFileInfo>();
  private latest: string | undefined;

  constructor(private readonly options: PasswordCsvGuideOptions) {}

  private now(): number {
    return (this.options.now ?? Date.now)();
  }

  /** Starts (or restarts) the watch: only files written from now on qualify, for the next five minutes. */
  start(): void {
    this.stop();
    this.generation += 1;
    this.startedAt = this.now();
    this.state = 'waiting';
    try {
      this.watcher = (this.options.watchDirectory ?? watchNonRecursive)(this.options.directory, (name) =>
        this.changed(name, this.generation)
      );
    } catch {
      // A Downloads folder that cannot be watched leaves the picker and drag-and-drop.
      this.watcher = undefined;
    }
    this.expiry = setTimeout(() => this.expire(), this.options.windowMs ?? GUIDE_WINDOW_MS);
    this.expiry.unref();
  }

  status(): GuideStatus {
    const info = this.latest ? this.files.get(this.latest) : undefined;
    if (this.state === 'found' && this.latest && info)
      return { state: 'found', candidate: { token: this.latest, name: info.name } };
    return { state: this.state === 'found' ? 'waiting' : this.state };
  }

  /** A file the person chose themselves (picker or drop): checked by the caller, remembered here under a token. */
  register(info: PasswordCsvFileInfo): GuideCandidate {
    const token = randomBytes(16).toString('hex');
    this.files.set(token, info);
    while (this.files.size > MAX_TOKENS) {
      const oldest = this.files.keys().next().value;
      if (oldest === undefined) break;
      this.files.delete(oldest);
    }
    return { token, name: info.name };
  }

  /** The file behind a token, or undefined for any token this guide did not issue. */
  resolve(token: string): PasswordCsvFileInfo | undefined {
    return this.files.get(token);
  }

  /** The token has been used: it cannot be used twice. */
  consume(token: string): void {
    this.files.delete(token);
    if (this.latest === token) {
      this.latest = undefined;
      if (this.state === 'found') this.state = 'waiting';
    }
  }

  stop(): void {
    this.generation += 1;
    this.watcher?.close();
    this.watcher = undefined;
    clearTimeout(this.expiry);
    this.expiry = undefined;
    for (const timer of this.timers.values()) clearTimeout(timer);
    this.timers.clear();
    this.files.clear();
    this.latest = undefined;
    this.state = 'idle';
  }

  private expire(): void {
    this.watcher?.close();
    this.watcher = undefined;
    for (const timer of this.timers.values()) clearTimeout(timer);
    this.timers.clear();
    if (this.state === 'waiting') this.state = 'expired';
  }

  private changed(name: string | null, generation: number, attempt = 0): void {
    // A directory watcher reports base names; anything with a separator is not one of its entries.
    if (!name || name !== basename(name) || generation !== this.generation || !this.watcher) return;
    clearTimeout(this.timers.get(name));
    const timer = setTimeout(() => {
      this.timers.delete(name);
      void this.check(name, generation, attempt);
    }, this.options.debounceMs ?? DEBOUNCE_MS);
    timer.unref();
    this.timers.set(name, timer);
  }

  private async check(name: string, generation: number, attempt: number): Promise<void> {
    const inspect = this.options.inspect ?? inspectPasswordCsvFile;
    const path = join(this.options.directory, name);
    try {
      const first = await inspect(path, { notBefore: this.startedAt });
      await sleep(this.options.settleMs ?? SETTLE_MS);
      const second = await inspect(path, { notBefore: this.startedAt });
      if (generation !== this.generation) return;
      if (second.size !== first.size || second.mtimeMs !== first.mtimeMs || second.ino !== first.ino) {
        if (attempt < SETTLE_ATTEMPTS) this.changed(name, generation, attempt + 1);
        return;
      }
      this.latest = this.register(second).token;
      this.state = 'found';
    } catch {
      // Not a finished password export: leave it alone.
    }
  }
}
