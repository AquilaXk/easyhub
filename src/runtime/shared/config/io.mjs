import { existsSync, mkdirSync, readdirSync, readFileSync, statSync } from 'node:fs';
import { basename, dirname } from 'node:path';
import {
  parseJsonText,
  quarantinePath,
  renameWithRetrySync,
  withFileLock,
  withFileLockSync,
  writeJsonAtomicAsync,
  writeJsonAtomicSync,
} from '../atomic-file.mjs';
import { bumpConfigInputEpoch } from '../config-epoch.mjs';
import { isPlainObject } from '../object.mjs';
import { resolvePluginData } from '../plugin-paths.mjs';
import { runtimeAsyncLocalStorage } from '../root-async-context.mjs';
import {
  backupUserData,
  backupUserDataAsync,
  ensureUserDataInitialized,
  findLegacyUserDataEvidence,
  isUserDataRecoveryExpected,
  loadLatestEasyHubConfigFromBackup,
  markUserDataInitialized,
} from '../user-data-guard.mjs';
import {
  canonicalizeUnifiedConfig,
  configPath,
  isFreshConfig,
  stripGeneratedMarker,
  withFreshDefaultsVersion,
} from './canonical.mjs';

// EASYHUB_CONFIG_READ_TTL_MS > 0 skips the freshness stat within the window; 0 stats on every read.
const CONFIG_READ_TTL_MS = (() => {
  const n = Number(process.env.EASYHUB_CONFIG_READ_TTL_MS);
  return Number.isFinite(n) && n >= 0 ? n : 0;
})();

// A replacement of the same size within the mtime's resolution still moves the
// inode (atomic rename) or the change time.
function statKey(st) {
  return `${st.mtimeMs}:${st.ctimeMs}:${st.size}:${st.ino}`;
}

const configFileKey = (st) => `${configPath()}|${st ? statKey(st) : 'missing'}`;

export function createConfigIo({ getWatcher }) {
  let configReadCache = null; // { raw, path, stat, atMs } | null
  // While a change notification runs its listeners (runConfigChangeListeners).
  let inNotificationPass = false;
  // The config file as the last read from disk or listener pass found it.
  let readSeenConfig = null;
  // The last config text that parsed on the read path, for withLastGoodConfigReads.
  let lastGoodConfig = null; // { path, raw } | null
  // Inside withLastGoodConfigReads.
  let lastGoodReads = false;
  // Config paths whose restore could not be persisted: the in-memory restore is
  // still served, but the failure is logged (and the write retried) only once
  // per process instead of on every read.
  const restorePersistFailed = new Set();
  const pendingWrites = new Set();
  const configWriteOwner = runtimeAsyncLocalStorage();

  function dropConfigReadCache() {
    configReadCache = null;
  }

  /** The file may have changed outside this cache (this process wrote it, or a
   *  caller knows it moved): drop the raw cache and mark the agent config
   *  snapshot stale so its next read rebuilds. */
  function invalidateConfigReadCache() {
    dropConfigReadCache();
    bumpConfigInputEpoch();
  }

  const watchTrusted = (entry) => entry.watch !== 0 && entry.watch === getWatcher().configWatchGeneration();

  // undefined when the cache cannot vouch for the file; null is a vouched-for missing config.
  function cachedRaw(now) {
    const cached = configReadCache;
    if (!cached) return undefined;
    if (watchTrusted(cached)) return cached.raw;
    if (CONFIG_READ_TTL_MS > 0 && now - cached.atMs < CONFIG_READ_TTL_MS) return cached.raw;
    try {
      if (statKey(statSync(configPath())) === cached.stat) {
        cached.atMs = now;
        return cached.raw;
      }
    } catch {}
    return undefined;
  }

  function currentConfigFileKey() {
    try {
      return configFileKey(statSync(configPath()));
    } catch {
      return configFileKey(null);
    }
  }

  function setReadSeenConfig(key) {
    readSeenConfig = key;
  }

  function setInNotificationPass(active) {
    inNotificationPass = active;
  }

  function sawConfigFile(st) {
    const previous = readSeenConfig;
    readSeenConfig = configFileKey(st);
    if (previous !== null && previous !== readSeenConfig) getWatcher().announceFoundChange();
  }

  // A missing config is remembered only under the watch (its creation is an
  // event); unwatched, every read looks again as before.
  function missingConfigEntry(watch, now) {
    return watch ? { raw: null, path: configPath(), stat: 'missing', atMs: now, watch, empty: false } : null;
  }

  // The cache entry of a missing config the watch vouches for. The init marker
  // sits in the watched directory, and its events drop the entry as well.
  function trustedMissingConfig() {
    const entry = configReadCache;
    return entry && entry.raw === null && watchTrusted(entry) ? entry : null;
  }

  function readRawFromDisk(watch, now) {
    let st;
    try {
      st = statSync(configPath());
    } catch (err) {
      if (err.code === 'ENOENT') {
        configReadCache = missingConfigEntry(watch, now);
        sawConfigFile(null);
        return null;
      }
      process.stderr.write(`[config] readConfigRawCached: unexpected stat error for ${configPath()}: ${err.message}\n`);
      throw err;
    }
    let raw;
    try {
      raw = readFileSync(configPath(), 'utf8');
    } catch (err) {
      if (err.code === 'ENOENT') {
        configReadCache = missingConfigEntry(watch, now);
        sawConfigFile(null);
        return null;
      }
      process.stderr.write(`[config] readJsonFile: unexpected read error for ${configPath()}: ${err.message}\n`);
      throw err;
    }
    configReadCache = { raw, path: configPath(), stat: statKey(st), atMs: now, watch };
    sawConfigFile(st);
    return raw;
  }

  function readConfigRawCached() {
    const now = Date.now();
    if (configReadCache && configReadCache.path !== configPath()) configReadCache = null;
    // Taken before the stat and read, so an event during them drops what they fill.
    const watch = getWatcher().configWatchGeneration();
    const hit = cachedRaw(now);
    return hit !== undefined ? hit : readRawFromDisk(watch, now);
  }

  // A config that cannot be read or parsed right now, read inside
  // withLastGoodConfigReads: the last one that parsed here stands in for it.
  function lastGoodConfigOr(error) {
    if (!lastGoodReads || lastGoodConfig?.path !== configPath()) throw error;
    return parseJsonText(lastGoodConfig.raw);
  }

  function quarantineMalformedConfig(parseErr) {
    const corrupt = quarantinePath(configPath());
    let keptAside = false;
    try {
      if (existsSync(configPath())) renameWithRetrySync(configPath(), corrupt);
      keptAside = existsSync(corrupt);
      if (keptAside) bumpConfigInputEpoch();
    } catch {}
    process.stderr.write(
      `[config] easyhub-config.json is malformed (${parseErr.message}). Renamed to ${corrupt}. Restore it or delete to start fresh.\n`
    );
    return keptAside;
  }

  function hasQuarantinedCopy() {
    const dir = dirname(configPath());
    const prefix = `${basename(configPath())}.corrupt-`;
    try {
      return readdirSync(dir).some((name) => name.startsWith(prefix));
    } catch {
      return false;
    }
  }

  function readConfigFile() {
    let raw;
    try {
      raw = readConfigRawCached();
    } catch (err) {
      return lastGoodConfigOr(err);
    }
    if (raw == null) return null;
    let parsed;
    try {
      parsed = parseJsonText(raw);
    } catch (err) {
      dropConfigReadCache();
      if (inNotificationPass) return lastGoodConfigOr(getWatcher().configMidWriteError(err));
      quarantineMalformedConfig(err);
      return null;
    }
    lastGoodConfig = { path: configPath(), raw };
    return parsed;
  }

  function writeConfigFile(data, postBackupReason = 'post-config-write') {
    // secret: true gives the config (it holds provider apiKeys) an owner-only ACL on Windows, where mode bits are advisory.
    mkdirSync(dirname(configPath()), { recursive: true, mode: 0o700 });
    try {
      backupUserData(resolvePluginData(), 'pre-config-write');
    } catch {}
    writeJsonAtomicSync(configPath(), data, { lock: false, fsyncDir: true, mode: 0o600, secret: true });
    // Our own write just changed configPath() on disk; drop the stale raw cache
    // synchronously so the next in-process readAll() reflects it immediately.
    invalidateConfigReadCache();
    try {
      markUserDataInitialized(resolvePluginData());
    } catch {}
    try {
      backupUserData(resolvePluginData(), postBackupReason);
    } catch {}
  }

  function writeAll(data, postBackupReason) {
    writeConfigFile(canonicalizeUnifiedConfig(data), postBackupReason);
    getWatcher().notifyConfigChanged();
  }

  function persistRestoredConfig(restored) {
    const filePath = configPath();
    if (restorePersistFailed.has(filePath)) return;
    try {
      const wrote = withFileLockSync(
        `${filePath}.lock`,
        () => {
          if (existsSync(filePath)) return false;
          writeAll(restored, 'post-restore');
          return true;
        },
        { timeoutMs: 0 }
      );
      if (wrote) {
        process.stderr.write(
          '[config] read: restored easyhub-config.json from latest user-data backup (missing after init) and saved it\n'
        );
      }
    } catch (err) {
      if (err?.code === 'ELOCKCONTENDED') return;
      restorePersistFailed.add(filePath);
      process.stderr.write(
        `[config] read: restored easyhub-config.json from latest user-data backup (missing after init); saving it failed, serving it from memory: ${err?.message || err}\n`
      );
    }
  }

  function readAll() {
    const parsed = readConfigFile();
    if (parsed != null) {
      // A data dir from before the in-dir init marker gets one (plus a first
      // scoped snapshot) once per process, so its config stays recoverable.
      try {
        ensureUserDataInitialized(resolvePluginData());
      } catch {}
      return canonicalizeUnifiedConfig(parsed);
    }
    const missing = trustedMissingConfig();
    if (missing?.empty) return {};
    let lookupFailed = false;
    if (isUserDataRecoveryExpected(resolvePluginData())) {
      let restored = null;
      try {
        restored = loadLatestEasyHubConfigFromBackup(resolvePluginData());
      } catch (err) {
        // A transient backup read failure: this read stays empty and the next
        // one retries (an RMW write refuses instead).
        lookupFailed = true;
        process.stderr.write(`[config] backup restore lookup failed: ${err.message}\n`);
      }
      if (restored && isPlainObject(restored)) {
        const config = canonicalizeUnifiedConfig(restored);
        persistRestoredConfig(config);
        return config;
      }
    }
    if (missing && !lookupFailed) missing.empty = true;
    return {};
  }

  // `keptAside`: the unusable config's bytes are preserved on disk, so with no
  // backup to restore a save starts from an empty config instead of refusing.
  function restoreAllForRmWOrThrow(reason, keptAside = false) {
    const restored = loadLatestEasyHubConfigFromBackup(resolvePluginData(), { fresh: true });
    if (restored && isPlainObject(restored)) {
      process.stderr.write(
        `[config] RMW read: restored easyhub-config.json from latest user-data backup (${reason})\n`
      );
      return restored;
    }
    if (keptAside) {
      process.stderr.write(
        `[config] RMW read: easyhub-config.json is unusable (${reason}); its bytes are kept aside and no backup exists; starting empty\n`
      );
      return {};
    }
    const legacy = findLegacyUserDataEvidence(resolvePluginData(), { fresh: true });
    if (legacy) {
      const err = new Error(
        `[config] easyhub-config.json is missing but this data dir (${resolvePluginData()}) was initialized by an older ` +
          `EasyHub build and no backup verified to belong to it was found; refusing to write a fresh config over a ` +
          `recoverable state. Restore easyhub-config.json from a backup under ${legacy.roots.join(' or ')}, or delete ` +
          `the legacy marker(s) to start fresh: ${legacy.markers.join(', ') || '(none; matching legacy backups are incomplete)'}`
      );
      err.code = 'EUSERDATARECOVERY';
      throw err;
    }
    throw new Error(
      `[config] easyhub-config.json is unreadable and no valid backup was found (${reason}); refusing section write that would wipe other sections`
    );
  }

  function readAllForRmW() {
    let raw;
    try {
      raw = readFileSync(configPath(), 'utf8');
    } catch (err) {
      if (err.code === 'ENOENT') {
        if (isUserDataRecoveryExpected(resolvePluginData(), { fresh: true })) {
          return restoreAllForRmWOrThrow('config file missing after user-data was initialized', hasQuarantinedCopy());
        }
        return {};
      }
      process.stderr.write(`[config] readAllForRmW: unexpected read error for ${configPath()}: ${err.message}\n`);
      throw err;
    }
    try {
      const parsed = parseJsonText(raw);
      if (!isPlainObject(parsed)) throw new SyntaxError('config root must be a JSON object');
      return parsed;
    } catch (parseErr) {
      if (inNotificationPass) throw getWatcher().configMidWriteError(parseErr);
      return restoreAllForRmWOrThrow(parseErr.message, quarantineMalformedConfig(parseErr));
    }
  }

  function withLastGoodConfigReads(fn) {
    const previous = [inNotificationPass, lastGoodReads];
    inNotificationPass = true;
    lastGoodReads = true;
    try {
      return fn();
    } finally {
      [inNotificationPass, lastGoodReads] = previous;
    }
  }

  function withConfigLock(fn) {
    return withFileLockSync(`${configPath()}.lock`, fn);
  }

  function readSection(section) {
    return stripGeneratedMarker(readAll()[section] ?? null) ?? {};
  }

  function readSectionStrict(section) {
    const parsed = parseJsonText(readFileSync(configPath(), 'utf8'));
    if (!isPlainObject(parsed)) throw new SyntaxError('config root must be a JSON object');
    return stripGeneratedMarker(parsed[section] ?? null) ?? {};
  }

  function readConfig() {
    return stripGeneratedMarker(readAll()) ?? {};
  }

  function updateConfig(updater) {
    let saved = null;
    withConfigLock(() => {
      const current = stripGeneratedMarker(readAllForRmW()) || {};
      const fresh = isFreshConfig(current);
      const next = typeof updater === 'function' ? updater({ ...current }) : updater;
      if (!isPlainObject(next)) throw new Error('[config] updateConfig updater must return an object');
      saved = withFreshDefaultsVersion(fresh, canonicalizeUnifiedConfig(stripGeneratedMarker(next) || {}));
      writeAll(saved);
    });
    return saved;
  }

  function updateSection(section, updater) {
    withConfigLock(() => {
      const all = readAllForRmW();
      const fresh = isFreshConfig(all);
      const current = stripGeneratedMarker(all[section] || {});
      all[section] = stripGeneratedMarker(typeof updater === 'function' ? updater(current) : updater);
      writeAll(withFreshDefaultsVersion(fresh, all));
    });
  }

  async function writeConfigFileAsync(data) {
    mkdirSync(dirname(configPath()), { recursive: true, mode: 0o700 });
    try {
      await backupUserDataAsync(resolvePluginData(), 'pre-config-write');
    } catch {}
    await writeJsonAtomicAsync(configPath(), data, { lock: false, fsyncDir: true, mode: 0o600, secret: true });
    // As in writeConfigFile: invalidate synchronously after the async
    // write resolves so this process never serves a stale cached config.
    invalidateConfigReadCache();
    try {
      markUserDataInitialized(resolvePluginData());
    } catch {}
    try {
      await backupUserDataAsync(resolvePluginData(), 'post-config-write');
    } catch {}
  }

  async function writeAllAsync(data) {
    await writeConfigFileAsync(canonicalizeUnifiedConfig(data));
    getWatcher().notifyConfigChanged();
  }

  function withConfigLockAsync(fn) {
    // Same reasoning as withConfigLock: the ACL belongs on the config file, not
    // on its lock marker, and icacls has no business inside the lock.
    return withFileLock(`${configPath()}.lock`, fn);
  }

  function trackConfigWrite(work) {
    let promise;
    try {
      promise = Promise.resolve(work());
    } catch (error) {
      promise = Promise.reject(error);
    }
    const owned = configWriteOwner.getStore();
    pendingWrites.add(promise);
    owned?.add(promise);
    const remove = () => {
      pendingWrites.delete(promise);
      owned?.delete(promise);
    };
    promise.then(remove, remove);
    return promise;
  }

  async function settleUntilEmpty(writes) {
    while (writes.size > 0) {
      await Promise.allSettled([...writes]);
    }
  }

  async function pendingConfigWrites() {
    await Promise.allSettled([...pendingWrites]);
  }

  function drainConfigWrites() {
    return settleUntilEmpty(pendingWrites);
  }

  function createConfigWriteOwner() {
    const writes = new Set();
    return {
      run: (fn) => configWriteOwner.run(writes, fn),
      settled: () => settleUntilEmpty(writes),
    };
  }

  function updateConfigAsync(updater) {
    return trackConfigWrite(async () => {
      let saved = null;
      await withConfigLockAsync(async () => {
        const current = stripGeneratedMarker(readAllForRmW()) || {};
        const fresh = isFreshConfig(current);
        const next = typeof updater === 'function' ? updater({ ...current }) : updater;
        if (!isPlainObject(next)) throw new Error('[config] updateConfigAsync updater must return an object');
        saved = withFreshDefaultsVersion(fresh, canonicalizeUnifiedConfig(stripGeneratedMarker(next) || {}));
        await writeAllAsync(saved);
      });
      return saved;
    });
  }

  function updateSectionAsync(section, updater) {
    return trackConfigWrite(() =>
      withConfigLockAsync(async () => {
        const all = readAllForRmW();
        const fresh = isFreshConfig(all);
        const current = stripGeneratedMarker(all[section] || {});
        all[section] = stripGeneratedMarker(typeof updater === 'function' ? updater(current) : updater);
        await writeAllAsync(withFreshDefaultsVersion(fresh, all));
      })
    );
  }

  return {
    dropConfigReadCache,
    invalidateConfigReadCache,
    currentConfigFileKey,
    setReadSeenConfig,
    setInNotificationPass,
    withLastGoodConfigReads,
    readSection,
    readSectionStrict,
    readConfig,
    updateConfig,
    updateSection,
    pendingConfigWrites,
    drainConfigWrites,
    createConfigWriteOwner,
    updateConfigAsync,
    updateSectionAsync,
  };
}
