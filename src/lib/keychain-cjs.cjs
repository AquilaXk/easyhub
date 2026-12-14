'use strict';

const { SERVICE, noticeSecretStoreFailure } = require('./keychain/common.cjs');
const { createSecretCache } = require('./keychain/cache.cjs');
const { createDarwinBackend } = require('./keychain/darwin.cjs');
const { createWin32Backend } = require('./keychain/win32.cjs');
const { createFallbackStore } = require('./keychain/fallback.cjs');
const { createLinuxBackend } = require('./keychain/linux.cjs');

// Shared bound for every synchronous keychain provider (DPAPI/PowerShell on
// Windows, security(1) on macOS, secret-tool on Linux). A single env override
// keeps them consistent.
const KEYCHAIN_TIMEOUT_MS = Number(process.env.EASYHUB_KEYCHAIN_TIMEOUT_MS || 15000);

const KEYCHAIN_CACHE_TTL_MS = (() => {
  const value = Number(process.env.EASYHUB_KEYCHAIN_CACHE_TTL_MS);
  return Number.isFinite(value) && value >= 0 ? value : Number.POSITIVE_INFINITY;
})();

function platform() {
  return process.platform;
}

let _prewarmPromise = null;
let _win32Backend = null;

const _cache = createSecretCache({
  service: SERVICE,
  ttlMs: KEYCHAIN_CACHE_TTL_MS,
  onInvalidateAccount: (account) => _win32Backend?.deleteExistsCache(account),
});

const _darwin = createDarwinBackend({
  service: SERVICE,
  timeoutMs: KEYCHAIN_TIMEOUT_MS,
  ttlMs: KEYCHAIN_CACHE_TTL_MS,
  cache: _cache,
});

_win32Backend = createWin32Backend({
  timeoutMs: KEYCHAIN_TIMEOUT_MS,
  ttlMs: KEYCHAIN_CACHE_TTL_MS,
  cache: _cache,
});

const _fallback = createFallbackStore({
  platform,
  cache: _cache,
});

const _linux = createLinuxBackend({
  service: SERVICE,
  timeoutMs: KEYCHAIN_TIMEOUT_MS,
  ttlMs: KEYCHAIN_CACHE_TTL_MS,
  cache: _cache,
  fallback: _fallback,
  platform,
  prewarmSlot: {
    get: () => _prewarmPromise,
    set: (promise) => {
      _prewarmPromise = promise;
    },
    run: () => prewarmSecrets(),
  },
});

const BACKENDS = {
  darwin: _darwin,
  linux: _linux,
  win32: _win32Backend,
};

function backend() {
  const selected = BACKENDS[platform()];
  if (!selected) throw new Error(`[keychain] unsupported platform: ${process.platform}`);
  return selected;
}

function invalidateSecretCache(account) {
  // Linux reads are cache-only after one snapshot: an external invalidation
  // means the snapshot may be stale, so the next read reloads it.
  if (process.platform === 'linux') {
    _linux.invalidateSnapshot();
    _prewarmPromise = null;
  }
  if (account == null) {
    _cache.clearAll();
    return;
  }
  _cache.invalidate(account);
}

async function _prewarmSecretsOnce() {
  try {
    if (platform() === 'linux') return await _linux.prewarmOnce();
    if (platform() !== 'win32' || KEYCHAIN_CACHE_TTL_MS === 0) return;
    await _win32Backend.prewarmOnce();
  } catch {
    // Prewarming is an optional startup optimization and must never fail boot.
  }
}

/** `accounts`: what macOS reads at warm-up, each by its own account name and
 *  nothing else; the other platforms warm from their own store and ignore it. */
function prewarmSecrets(accounts = []) {
  if (platform() === 'darwin') return _darwin.prewarm(accounts);
  _prewarmPromise ??= _prewarmSecretsOnce();
  return _prewarmPromise;
}

/** Passive refresh, called on provider-setup reads. While readable it detects a
 *  keyring that locked meanwhile (no prompt) and, once the snapshot is older
 *  than the TTL (or, for a window-focus re-check, `force`, at most every
 *  LINUX_RECHECK_MIN_MS), re-snapshots it so external changes are picked up.
 *  Resolves true when cached values changed. Never prompts. */
function refreshKeychainStatus(options) {
  return _linux.refreshStatus(options);
}

/** Re-read a Linux keyring that previously failed (locked, tool missing, bad
 *  snapshot) — e.g. after the user unlocked it. Resolves true when this call
 *  recovered it, so callers can drop caches built while it was unavailable. */
function retryKeychain(options) {
  return _linux.retry(options);
}

/** Linux keyring health for the UI: ok | locked | missing | unreachable | error |
 *  unknown. `fallback` is true only when a keychain write/read confirmed that
 *  this host has no provider, so secrets live in the private secrets file
 *  instead: a working store, not a failure to report. A locked or unreachable
 *  keyring is never a fallback. */
function keychainStatus() {
  return _linux.status();
}

function onKeychainRecovered(listener) {
  return _linux.onRecovered(listener);
}

function onSecretsChanged(listener) {
  return _cache.onSecretsChanged(listener);
}

function hasFallbackSecret(account) {
  return _fallback.hasFallbackSecret(account);
}

// A cached answer. A cached absence (macOS remembers "not found") says only that
// the keychain holds nothing, so the fallback file still answers, exactly as it
// does for an uncached read.
function _cachedSecret(account, cached) {
  return cached ?? _fallback.get(account);
}

function getSecret(account) {
  const cached = _cache.get(account);
  if (cached !== undefined) return _cachedSecret(account, cached);
  // Windows, already found to hold no DPAPI file in this synchronous run: the
  // run's memo answers, without another disk access.
  if (platform() === 'win32' && _win32Backend.hasCachedAbsence(account)) return _fallback.get(account);
  let value;
  try {
    value = backend().get(account);
  } catch (error) {
    // Unreadable keychain (no provider, locked, not read yet): a secret saved
    // to the fallback file is still there; otherwise the keychain error stands.
    const stored = _fallback.getQuiet(account);
    if (stored == null) {
      // A Linux read also throws while the keyring is still being read at
      // startup; its real failures are reported by _noteKeychainFailure.
      if (platform() !== 'linux') noticeSecretStoreFailure();
      throw error;
    }
    return stored;
  }
  _cache.set(account, value);
  if (value == null && platform() === 'win32') _win32Backend.noteAbsence(account);
  return value ?? _fallback.get(account);
}

function hasSecret(account) {
  const cached = _cache.get(account);
  if (cached !== undefined) return cached != null || hasFallbackSecret(account);
  if (platform() === 'win32') return _win32Backend.dpApiFileExists(account);
  try {
    return getSecret(account) != null;
  } catch {
    return false;
  }
}

function setSecret(account, value) {
  let stored = false;
  let viaFile = false;
  try {
    try {
      backend().set(account, value);
      _linux.noteSyncOutcome(null);
      _fallback.supersede(account);
    } catch (error) {
      _linux.noteSyncOutcome(error);
      if (!_fallback.usesFallback(error)) throw error;
      _fallback.set(account, value, error);
      viaFile = true;
    }
    stored = true;
  } catch (error) {
    noticeSecretStoreFailure();
    throw error;
  } finally {
    _cache.invalidate(account);
    if (stored && !viaFile && (platform() === 'linux' || platform() === 'darwin')) _cache.set(account, value);
  }
}

function deleteSecret(account) {
  let deleted = false;
  try {
    _fallback.remove(account);
    try {
      backend().delete(account);
      _linux.noteSyncOutcome(null);
      deleted = true;
    } catch (error) {
      _linux.noteSyncOutcome(error);
      // No keychain provider here: nothing can be stored in it to delete.
      if (!_fallback.usesFallback(error)) throw error;
    }
  } finally {
    _cache.invalidate(account);
    // The next read of a key just deleted here is a known absence.
    if (deleted && platform() === 'darwin') _cache.miss(account);
  }
}

// Async entry points: on Linux the secret-tool child runs without blocking the
// event loop; other platforms keep their existing (sync) providers.
async function getSecretAsync(account) {
  const cached = _cache.get(account);
  if (cached !== undefined) return _cachedSecret(account, cached);
  const b = backend();
  if (!b.getAsync) return getSecret(account);
  if (_linux.isLoaded()) return _fallback.get(account);
  const generation = _cache.generationOf(account);
  let value;
  try {
    value = await b.getAsync(account);
  } catch (error) {
    _linux.noteFailure(error);
    const stored = _fallback.getQuiet(account);
    if (stored == null) throw error;
    return stored;
  }
  _linux.noteOk();
  if (_cache.generationOf(account) === generation) _cache.set(account, value);
  return value ?? _fallback.get(account);
}

async function setSecretAsync(account, value) {
  const b = backend();
  if (!b.setAsync) return setSecret(account, value);
  let stored = false;
  let viaFile = false;
  try {
    try {
      await b.setAsync(account, value);
      _linux.noteOk();
      _fallback.supersede(account);
    } catch (error) {
      _linux.noteFailure(error);
      if (!_fallback.usesFallback(error)) throw error;
      _fallback.set(account, value, error);
      viaFile = true;
    }
    stored = true;
  } catch (error) {
    noticeSecretStoreFailure();
    throw error;
  } finally {
    _cache.invalidate(account);
    if (stored && !viaFile) _cache.set(account, value);
  }
}

async function deleteSecretAsync(account) {
  const b = backend();
  if (!b.deleteAsync) return deleteSecret(account);
  try {
    _fallback.remove(account);
    try {
      await b.deleteAsync(account);
      _linux.noteOk();
    } catch (error) {
      _linux.noteFailure(error);
      // No keychain provider here: nothing can be stored in it to delete.
      if (!_fallback.usesFallback(error)) throw error;
    }
  } finally {
    _cache.invalidate(account);
  }
}

module.exports = {
  getSecret,
  setSecret,
  deleteSecret,
  getSecretAsync,
  setSecretAsync,
  deleteSecretAsync,
  hasSecret,
  hasFallbackSecret,
  keychainStatus,
  invalidateSecretCache,
  prewarmSecrets,
  retryKeychain,
  refreshKeychainStatus,
  onKeychainRecovered,
  onSecretsChanged,
  SERVICE,
};
