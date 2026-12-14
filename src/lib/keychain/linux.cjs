'use strict';

const { KEYRING_UNAVAILABLE, noticeSecretStoreFailure } = require('./common.cjs');
const {
  LINUX_LOCKED_MESSAGE,
  LINUX_UNREACHABLE_MESSAGE,
  SECRET_TOOL_MISSING_MESSAGE,
  createLinuxTransport,
  keyringUnavailable,
  parseSecretToolSearchAccounts,
  secretToolFailure,
  secretToolMissing,
} = require('./linux-transport.cjs');

// Linux keyring backend: snapshot prewarming, health state, background retry,
// and sync/async CRUD over the secret-tool/gdbus transport.

function createLinuxBackend({ service, timeoutMs, ttlMs, cache, fallback, platform, prewarmSlot }) {
  const prewarmTimeoutMs = Number(process.env.EASYHUB_KEYCHAIN_PREWARM_TIMEOUT_MS || 4000);
  const prewarmRetryMs = Number(process.env.EASYHUB_KEYCHAIN_RETRY_MS || 5000);
  // An explicit "Unlock keyring" waits on the user typing a password.
  const interactiveTimeoutMs = Number(process.env.EASYHUB_KEYCHAIN_INTERACTIVE_TIMEOUT_MS || 120000);
  // A window-focus re-check skips the TTL but not this floor (focus can flap).
  const recheckMinMs = Number(process.env.EASYHUB_KEYCHAIN_RECHECK_MIN_MS || 2000);
  const snapshotTtlMs = Number(process.env.EASYHUB_KEYCHAIN_SNAPSHOT_TTL_MS || 45000);

  const { secretTool, secretToolAsync, searchEasyHubItems, itemAccount, isGdbusMissing } = createLinuxTransport({
    service,
    timeoutMs,
  });

  let loadedUntil = 0;
  let lastFailureAt = 0;
  let prewarmInFlight = false;
  let snapshotAt = 0;
  let snapshotChanged = false;
  let bgTimer = null;
  let bgAttempt = 0;
  let interactiveUnlock = false;
  let prewarmInteractive = false;
  const recoveryListeners = new Set();
  let statusState = { state: 'unknown', message: '' };

  function noteOk() {
    statusState = { state: 'ok', message: '' };
    bgAttempt = 0;
    clearTimeout(bgTimer);
    bgTimer = null;
  }

  /** Subscribe to a failed Linux keyring becoming readable (e.g. user unlocked it). */
  function onRecovered(listener) {
    recoveryListeners.add(listener);
    return () => recoveryListeners.delete(listener);
  }

  // While the keyring is locked/failing nothing may depend on a read to retry, so
  // retry in the background with a bounded backoff (5s → 10s). A missing
  // secret-tool cannot fix itself and is not retried.
  function scheduleBackgroundRetry() {
    if (bgTimer || statusState.state === 'missing' || isGdbusMissing()) return;
    const delay = Math.min(prewarmRetryMs * 2, prewarmRetryMs + bgAttempt * (prewarmRetryMs / 2));
    bgAttempt++;
    bgTimer = setTimeout(async () => {
      bgTimer = null;
      await retry();
    }, delay);
    bgTimer.unref?.();
  }

  function noteFailure(error) {
    const message = String(error?.message || error);
    let state = 'error';
    if (error?.code === 'KEYRING_UNREACHABLE') state = 'unreachable';
    else if (/not installed/.test(message)) state = 'missing';
    else if (/locked|timed out/.test(message)) state = 'locked';
    // Only a confirmed missing provider counts. A failed passive probe
    // (KEYRING_UNREACHABLE: gdbus missing, unparsable reply) proves nothing, so
    // it keeps its warning and recovery action.
    statusState = { state, message, unavailable: error?.code === KEYRING_UNAVAILABLE };
    // No provider at all means the private secrets file serves instead (a
    // working store), and an inconclusive passive probe proves no failure.
    if (error?.code !== KEYRING_UNAVAILABLE && error?.code !== 'KEYRING_UNREACHABLE') noticeSecretStoreFailure();
  }

  // Sync entry points feed the same health the async ones do (Linux only).
  function noteSyncOutcome(error) {
    if (platform() !== 'linux') return;
    if (error) noteFailure(error);
    else noteOk();
  }

  function status() {
    const { unavailable, ...rest } = statusState;
    const isFallback = unavailable === true && platform() === 'linux';
    // `unsafeStore` ({ path: the secrets directory, kind: type | owner |
    // permissions }, never a value) says the private file store is being ignored
    // because its layout is unsafe — see fallback.unsafeStore.
    const unsafe = isFallback ? fallback.unsafeStore() : null;
    return {
      ...rest,
      fallback: isFallback,
      ...(unsafe ? { unsafeStore: { path: unsafe.dir, kind: unsafe.kind } } : {}),
    };
  }

  function isLoaded() {
    return loadedUntil > Date.now();
  }

  function invalidateSnapshot() {
    loadedUntil = 0;
  }

  function getBlocking(account) {
    const r = secretTool(['lookup', 'service', service, 'account', account]);
    if (r.status === 0) return r.stdout;
    if ((r.stderr || '').trim()) throw secretToolFailure('lookup', r);
    return null;
  }

  function get(account) {
    if (ttlMs === 0) return getBlocking(account);
    if (isLoaded()) return null;
    if (Date.now() - lastFailureAt > prewarmRetryMs) void prewarmSlot.run();
    throw new Error(
      statusState.message ||
        '[keychain] the Linux keyring has not been read yet — unlock your keyring (log in again or open Passwords and Keys)'
    );
  }

  // `secret-tool search --unlock` is what raises the unlock prompt; a plain search lists locked items without attributes and never asks.
  async function accountsToRead(interactive, remaining) {
    let found = await searchEasyHubItems();
    if (found === null && !interactive) {
      // An inconclusive passive probe is "unreachable" only while a provider may
      // exist. If secret-tool itself is not installed (headless host without
      // gdbus either) that is a confirmed missing provider, not a warning.
      if (await secretToolMissing()) throw keyringUnavailable(SECRET_TOOL_MISSING_MESSAGE);
      const error = new Error(LINUX_UNREACHABLE_MESSAGE);
      error.code = 'KEYRING_UNREACHABLE';
      throw error;
    }
    const listAccounts = async (args) => {
      const r = await secretToolAsync(args, undefined, remaining());
      // Exit 1 with an empty stderr just means "no items".
      if (r.status !== 0 && (r.stderr || '').trim()) throw secretToolFailure('search', r);
      return { accounts: parseSecretToolSearchAccounts(r.stdout, r.stderr), lockedLeft: false };
    };
    if (found !== null && found.unlocked.length === 0 && found.locked.length === 0) {
      return listAccounts(['search', '--all', 'service', service]);
    }
    if (interactive && (found === null || found.locked.length > 0)) {
      const unlock = await secretToolAsync(['search', '--all', '--unlock', 'service', service], undefined, remaining());
      found = await searchEasyHubItems();
      if (found === null) {
        if (unlock.status !== 0 && (unlock.stderr || '').trim()) throw secretToolFailure('search', unlock);
        return { accounts: parseSecretToolSearchAccounts(unlock.stdout, unlock.stderr), lockedLeft: false };
      }
    }
    const names = await Promise.all(found.unlocked.map((objectPath) => itemAccount(objectPath)));
    if (names.includes(null)) {
      const error = new Error(LINUX_UNREACHABLE_MESSAGE);
      error.code = 'KEYRING_UNREACHABLE';
      throw error;
    }
    return { accounts: [...new Set(names.filter(Boolean))], lockedLeft: found.locked.length > 0 };
  }

  function deadlineOf(interactive) {
    const deadline = Date.now() + (interactive ? interactiveTimeoutMs : prewarmTimeoutMs);
    return () => {
      const ms = deadline - Date.now();
      if (ms <= 0) {
        const error = new Error(LINUX_LOCKED_MESSAGE);
        error.detail = 'prewarm deadline exceeded';
        throw error;
      }
      return ms;
    };
  }

  function replaceCacheFromSnapshot(fresh, generations, lockedLeft) {
    const prefix = `${service}\0`;
    let changed = false;
    // EasyHub items in a locked collection cannot be listed: a cached account the
    // readable items no longer show may live there, so nothing is dropped.
    for (const key of lockedLeft ? [] : cache.keys()) {
      if (!key.startsWith(prefix)) continue;
      const account = key.slice(prefix.length);
      if (cache.generationOf(account) !== (generations.get(account) || 0)) continue;
      if (!fresh.has(account)) {
        cache.deleteKey(key);
        changed = true;
      }
    }
    for (const [account, value] of fresh) {
      if (cache.generationOf(account) !== (generations.get(account) || 0)) continue;
      if (cache.get(account) !== value) changed = true;
      cache.set(account, value);
    }
    return changed;
  }

  function markSnapshotLoaded(changed) {
    snapshotAt = Date.now();
    const firstLoad = !isLoaded();
    loadedUntil = ttlMs === Number.POSITIVE_INFINITY ? Number.POSITIVE_INFINITY : Date.now() + ttlMs;
    if (changed || firstLoad) cache.noteSecretsChanged();
    lastFailureAt = 0;
    const recovered = statusState.state !== 'ok' && statusState.state !== 'unknown';
    noteOk();
    if (recovered) {
      for (const listener of [...recoveryListeners]) {
        try {
          listener();
        } catch {
          /* listener failures must not break keyring recovery */
        }
      }
    }
  }

  async function prewarmOnce() {
    prewarmInFlight = true;
    const interactive = interactiveUnlock;
    prewarmInteractive = interactive;
    try {
      if (ttlMs === 0) return;
      const remaining = deadlineOf(interactive);
      const epoch = cache.getEpoch();
      const generations = cache.snapshotGenerations();
      const { accounts, lockedLeft } = await accountsToRead(interactive, remaining);
      if (cache.getEpoch() !== epoch) return;
      const values = [];
      for (const account of accounts) {
        const value = await getAsync(account, remaining());
        if (value !== null) values.push([account, value]);
      }
      if (cache.getEpoch() !== epoch) return;
      const changed = replaceCacheFromSnapshot(new Map(values), generations, lockedLeft);
      snapshotChanged = changed;
      if (lockedLeft) {
        const error = new Error(LINUX_LOCKED_MESSAGE);
        error.detail = 'EasyHub items sit in a locked collection (passive search)';
        if (changed) cache.noteSecretsChanged();
        throw error;
      }
      markSnapshotLoaded(changed);
    } catch (error) {
      lastFailureAt = Date.now();
      noteFailure(error);
      prewarmSlot.set(null);
      scheduleBackgroundRetry();
    } finally {
      prewarmInFlight = false;
    }
  }

  async function refreshStatus({ force = false } = {}) {
    if (platform() !== 'linux' || statusState.state !== 'ok' || ttlMs === 0) return false;
    const age = Date.now() - snapshotAt;
    if (age >= (force ? recheckMinMs : snapshotTtlMs)) {
      if (prewarmInFlight && prewarmSlot.get()) await prewarmSlot.get();
      else {
        prewarmSlot.set(null);
        snapshotChanged = false;
        await prewarmSlot.run();
      }
      return snapshotChanged;
    }
    const found = await searchEasyHubItems();
    if (found && found.locked.length > 0) {
      statusState = { state: 'locked', message: LINUX_LOCKED_MESSAGE };
      scheduleBackgroundRetry();
    }
    return false;
  }

  async function retry({ interactive = false } = {}) {
    if (platform() !== 'linux' || statusState.state === 'ok' || statusState.state === 'unknown') return false;
    if (prewarmInFlight && prewarmSlot.get()) {
      await prewarmSlot.get();
      if (statusState.state === 'ok' || interactive !== true || prewarmInteractive) {
        return statusState.state === 'ok';
      }
    }
    prewarmSlot.set(null);
    interactiveUnlock = interactive === true;
    try {
      await prewarmSlot.run();
    } finally {
      interactiveUnlock = false;
    }
    return statusState.state === 'ok';
  }

  function set(account, value) {
    const r = secretTool(['store', `--label=${service} ${account}`, 'service', service, 'account', account], value);
    if (r.status !== 0) throw secretToolFailure('store', r);
  }

  function remove(account) {
    const r = secretTool(['clear', 'service', service, 'account', account]);
    if (r.status !== 0 && (r.stderr || '').trim()) throw secretToolFailure('clear', r);
  }

  async function getAsync(account, callTimeoutMs) {
    const r = await secretToolAsync(['lookup', 'service', service, 'account', account], undefined, callTimeoutMs);
    if (r.status === 0) return r.stdout;
    if ((r.stderr || '').trim()) throw secretToolFailure('lookup', r);
    return null;
  }

  async function setAsync(account, value) {
    const r = await secretToolAsync(
      ['store', `--label=${service} ${account}`, 'service', service, 'account', account],
      value
    );
    if (r.status !== 0) throw secretToolFailure('store', r);
  }

  async function deleteAsync(account) {
    const r = await secretToolAsync(['clear', 'service', service, 'account', account]);
    if (r.status !== 0 && (r.stderr || '').trim()) throw secretToolFailure('clear', r);
  }

  return {
    get,
    set,
    delete: remove,
    getAsync,
    setAsync,
    deleteAsync,
    prewarmOnce,
    refreshStatus,
    retry,
    status,
    onRecovered,
    noteSyncOutcome,
    noteOk,
    noteFailure,
    isLoaded,
    invalidateSnapshot,
  };
}

module.exports = { createLinuxBackend };
