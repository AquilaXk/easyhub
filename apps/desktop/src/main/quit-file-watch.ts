import { type FSWatcher, watch } from 'node:fs';
import { stat } from 'node:fs/promises';
import { basename, dirname, join } from 'node:path';

export const QUIT_REQUEST_FILENAME = 'quit-request';
export const DEFAULT_QUIT_FILE_FALLBACK_INTERVAL_MS = 1_000;

export interface QuitFileWatcherHandle {
  stop(): void;
  readonly stopped: boolean;
}

export interface WatchQuitFileOptions {
  /** Full path to the quit sentinel file (overrides `directory` + `filename`). */
  readonly filePath?: string;
  /** Directory containing the quit sentinel file (used when `filePath` is omitted). */
  readonly directory?: string;
  /** Sentinel file name inside `directory` (defaults to `quit-request`). */
  readonly filename?: string;
  /** Async stat fallback interval in ms (defaults to 1000ms). */
  readonly fallbackIntervalMs?: number;
  /** Invoked at most once when the quit sentinel file is observed. */
  readonly onQuitRequest: () => void;
  /** Injectable async stat implementation for tests. */
  readonly statImpl?: (path: string) => Promise<unknown>;
  /** Injectable fs.watch implementation for tests. */
  readonly watchImpl?: typeof watch;
}

/**
 * Watches for a quit sentinel file completely off the main thread using async `fs.watch`
 * paired with a non-blocking async `stat` fallback (zero `statSync`/`existsSync` calls).
 * Timers and watchers are unref'd and closed cleanly on trigger or `stop()`.
 */
export function watchQuitRequestFile(options: WatchQuitFileOptions): QuitFileWatcherHandle {
  const targetPath = options.filePath ?? join(options.directory ?? '', options.filename ?? QUIT_REQUEST_FILENAME);
  const targetDir = dirname(targetPath);
  const targetName = basename(targetPath);
  const fallbackIntervalMs = Math.max(25, options.fallbackIntervalMs ?? DEFAULT_QUIT_FILE_FALLBACK_INTERVAL_MS);
  const statImpl = options.statImpl ?? stat;
  const watchImpl = options.watchImpl ?? watch;

  let stopped = false;
  let triggered = false;
  let probing = false;
  let pendingRecheck = false;
  let watcher: FSWatcher | null = null;
  let fallbackTimer: ReturnType<typeof setInterval> | null = null;

  const stop = (): void => {
    if (stopped) return;
    stopped = true;
    if (fallbackTimer) {
      clearInterval(fallbackTimer);
      fallbackTimer = null;
    }
    if (watcher) {
      try {
        watcher.close();
      } catch {
        /* already closed */
      }
      watcher = null;
    }
  };

  const trigger = (): void => {
    if (stopped || triggered) return;
    triggered = true;
    stop();
    options.onQuitRequest();
  };

  const probeAsync = (): void => {
    if (stopped || triggered) return;
    if (probing) {
      pendingRecheck = true;
      return;
    }
    probing = true;
    void statImpl(targetPath).then(
      () => {
        probing = false;
        trigger();
      },
      () => {
        probing = false;
        if (pendingRecheck && !stopped && !triggered) {
          pendingRecheck = false;
          probeAsync();
        }
      }
    );
  };

  // Start async directory watcher (non-persistent so it never pins process exit).
  try {
    watcher = watchImpl(targetDir, { persistent: false }, (_eventType, changedName) => {
      if (stopped || triggered) return;
      if (changedName && String(changedName) !== targetName) return;
      probeAsync();
    });
    watcher.on('error', () => {
      if (watcher) {
        try {
          watcher.close();
        } catch {
          /* already closed */
        }
        watcher = null;
      }
    });
  } catch {
    watcher = null;
  }

  // Non-blocking async stat fallback covers missing directories, network FS, and missed OS events.
  fallbackTimer = setInterval(probeAsync, fallbackIntervalMs);
  fallbackTimer.unref?.();

  // Check asynchronously right away in case the sentinel already exists before the watch began.
  probeAsync();

  return {
    stop,
    get stopped() {
      return stopped;
    },
  };
}
