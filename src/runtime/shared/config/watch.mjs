import { readFileSync } from 'node:fs';
import { basename, dirname, join } from 'node:path';
import { watchDirectory } from '../directory-watch.mjs';
import { USER_DATA_INIT_MARKER } from '../user-data-guard.mjs';
import { SECRETS_MARKER_FILE } from './secrets-marker.mjs';

const CONFIG_CHANGE_DEBOUNCE_MS = 100;
const WATCHED_FILES = new Set(['easyhub-config.json', SECRETS_MARKER_FILE]);
const CONFIG_DIR_FILES = [...WATCHED_FILES, USER_DATA_INIT_MARKER];

/** The shared directory watch (directory-watch.mjs `watchDirectory`); tests
 *  substitute failing watches. `vouches`: a live watch's silence means the
 *  files are unchanged, so reads under it skip the file. Not on macOS: there a
 *  directory watch hears only some time after it returns, and every watch the
 *  process starts or closes restarts all of them (libuv's one FSEvents
 *  stream), so a change made meanwhile is never heard. */
export const configWatchDeps = { watch: watchDirectory, vouches: process.platform !== 'darwin' };

export function createConfigWatcher({
  configPath,
  dropReadCache,
  invalidateReadCache,
  syncSecretsMarker,
  consumeSecretsChangedSincePass,
  ensureSecretsBaseline,
  prewarmSecrets,
  getCurrentFileKey,
  setReadSeenConfig,
  setInNotificationPass,
  scheduleTimer = setTimeout,
}) {
  const listeners = new Set();
  let changeTimer = null;
  let changePass = Promise.resolve();
  // `{ close(), trusted }`: the subscription to the config directory's files.
  let watcher = null;
  // While the config directory cannot be watched (missing, or its watch
  // failed): the subscription that waits for it to be named, in the nearest
  // ancestor that can be watched.
  let waiter = null;
  let watchDir = '';
  // The watched files' bytes at the last listener pass (or the first subscribe).
  // A pass caused only by the watch finds nothing to do when they are unchanged,
  // e.g. another process rewriting a marker with identical content.
  let changeForced = false;
  let lastWatchedContent = null;
  // Moves each time a directory watch starts; 0 while none runs for the current
  // config directory, while nothing would hear that directory replaced, or where
  // no watch vouches (its reads are then checked by stat). A raw read records it (readConfigRawCached).
  let watchStarts = 0;

  function configChangePassSettled() {
    return changePass;
  }

  function stopConfigWatcher() {
    const active = [watcher, waiter];
    watcher = null;
    waiter = null;
    watchDir = '';
    for (const item of active) item?.close();
  }

  function watchedContent() {
    const dir = dirname(configPath());
    return [...WATCHED_FILES].map((file) => {
      try {
        return readFileSync(join(dir, file), 'latin1');
      } catch {
        return null;
      }
    });
  }

  function configMidWriteError(parseErr) {
    // That next pass runs the listeners even when the completed bytes equal the
    // ones the previous pass recorded (the save completed back to them).
    changeForced = true;
    const error = new Error(
      `[config] easyhub-config.json does not parse yet (${parseErr.message}); keeping the current config`
    );
    error.code = 'ECONFIG_MID_WRITE';
    return error;
  }

  async function runConfigChangeListeners() {
    const forced = changeForced;
    changeForced = false;
    // The key before the bytes: a change between them is then found by the next read.
    setReadSeenConfig(getCurrentFileKey());
    const content = watchedContent();
    const last = lastWatchedContent;
    if (!forced && Array.isArray(last) && last.every((value, index) => value === content[index])) return;
    lastWatchedContent = content;
    // Before any listener runs, so each one reads the changed config.
    invalidateReadCache();
    // A Linux keyring is read only through a snapshot, which the invalidation
    // dropped: re-take it so listeners reload the changed keys.
    const secretsChanged = syncSecretsMarker().length > 0 || consumeSecretsChangedSincePass();
    if (secretsChanged && process.platform === 'linux') {
      try {
        await prewarmSecrets?.();
      } catch {}
    }
    setInNotificationPass(true);
    try {
      for (const listener of [...listeners]) {
        try {
          listener();
        } catch {}
      }
    } finally {
      setInNotificationPass(false);
    }
  }

  // In-process writes and a re-established watch always run the listeners (a
  // secret stored while its marker write failed changes no watched byte).
  function notifyConfigChanged({ fromWatch = false } = {}) {
    if (!listeners.size) return;
    if (!fromWatch) changeForced = true;
    // Trailing debounce: the pass reads after the last event of a burst.
    if (changeTimer) clearTimeout(changeTimer);
    changeTimer = scheduleTimer(() => {
      changeTimer = null;
      changePass = runConfigChangeListeners();
    }, CONFIG_CHANGE_DEBOUNCE_MS);
    changeTimer.unref?.();
  }

  // Where no watch vouches, a change a read finds by its own check (the config
  // file's stat, the secrets marker's) goes the way a watch event's does.
  function announceFoundChange() {
    if (!configWatchDeps.vouches && watchDir === dirname(configPath())) notifyConfigChanged({ fromWatch: true });
  }

  function configWatchGeneration() {
    if (!configWatchDeps.vouches || !watcher?.trusted || watchDir !== dirname(configPath())) return 0;
    return watchStarts;
  }

  // Throws what the watch throws when `dir` cannot be watched now.
  function watchConfigDir(dir) {
    const nextWatcher = configWatchDeps.watch(dir, CONFIG_DIR_FILES, {
      replace: true,
      onEvent: (_event, name) => {
        // The raw read goes stale at once (the listener pass is debounced). An
        // event with no name — also the directory replaced — may be any file.
        dropReadCache();
        if (name !== USER_DATA_INIT_MARKER) notifyConfigChanged({ fromWatch: true });
      },
      // A watch that errors or closes on its own (or finds the directory gone
      // after a replacement) no longer reports the live directory: its reads
      // stop being trusted at once, and it waits to be named again.
      onLost: () => {
        if (watcher !== nextWatcher) return;
        watcher = null;
        dropReadCache();
        waitForConfigDir(dir, dir);
      },
    });
    watchStarts += 1;
    watcher = nextWatcher;
  }

  function waitForConfigDir(dir, failed) {
    for (let step = failed; dirname(step) !== step; step = dirname(step)) {
      try {
        // Replaced, the ancestor's watch would follow the moved one: it follows its parent too.
        const nextWaiter = configWatchDeps.watch(dirname(step), [basename(step)], {
          replace: true,
          onEvent: () => {
            if (waiter === nextWaiter) configDirNamed(dir);
          },
          onLost: () => {
            if (waiter !== nextWaiter) return;
            waiter = null;
            waitForConfigDir(dir, dirname(step));
          },
        });
        waiter = nextWaiter;
        return;
      } catch {}
    }
  }

  // An event named the way to the config directory: watch it if it is there
  // now (announcing what changed while it was not watched), else wait closer.
  function configDirNamed(dir) {
    const activeWaiter = waiter;
    waiter = null;
    try {
      watchConfigDir(dir);
    } catch {
      waitForConfigDir(dir, dir);
      return;
    } finally {
      // Let go only now: a wait that resumes on the same ancestor keeps its watch.
      activeWaiter.close();
    }
    dropReadCache();
    notifyConfigChanged();
  }

  function ensureConfigWatcher() {
    const dir = dirname(configPath());
    if ((watcher || waiter) && watchDir === dir) return;
    stopConfigWatcher();
    watchDir = dir;
    try {
      watchConfigDir(dir);
    } catch {
      waitForConfigDir(dir, dir);
    }
  }

  /** Subscribe to persisted config and secret changes (this process or another),
   *  each announced once, after a 100 ms debounce. Returns unsubscribe. This
   *  process's writes are announced at once. Another process's are announced on
   *  the watch event where the watch vouches (configWatchDeps.vouches). Where it
   *  does not (macOS), the event may never come: the change is announced at the
   *  latest by the next read in this process that checks the file it changed,
   *  and while nothing reads, nothing is announced. */
  function subscribeConfigChange(listener) {
    // Another data dir's bytes are no baseline: equal bytes there would hide a change here.
    if (!listeners.size || watchDir !== dirname(configPath())) {
      setReadSeenConfig(getCurrentFileKey());
      lastWatchedContent = watchedContent();
    }
    listeners.add(listener);
    // The first subscriber fixes the secret baseline this process applies from.
    ensureSecretsBaseline();
    ensureConfigWatcher();
    return () => {
      listeners.delete(listener);
      if (!listeners.size) {
        if (changeTimer) clearTimeout(changeTimer);
        changeTimer = null;
        stopConfigWatcher();
      }
    };
  }

  return {
    configChangePassSettled,
    configMidWriteError,
    notifyConfigChanged,
    announceFoundChange,
    configWatchGeneration,
    subscribeConfigChange,
  };
}
