'use strict';

const childProcess = require('node:child_process');
const { KEYRING_UNAVAILABLE, isWSL, keychainDebug, noticeSecretStoreFailure } = require('./common.cjs');

// linux/WSL: secret-tool. Items carry the attributes service and account, as earlier keytar-based builds wrote them.

const SECRETS_DEST = 'org.freedesktop.secrets';
const SECRETS_ROOT = '/org/freedesktop/secrets';
const SECRET_SERVICE_IFACE = 'org.freedesktop.Secret.Service';
const SECRET_ITEM_IFACE = 'org.freedesktop.Secret.Item';

const LINUX_LOCKED_MESSAGE =
  '[keychain] the keyring is locked — unlock it (log in again or open Passwords and Keys) and retry';
const LINUX_UNREACHABLE_MESSAGE =
  '[keychain] the keyring is not reachable — make sure it is running, then use Unlock keyring / Retry';
const SECRET_TOOL_MISSING_MESSAGE =
  '[keychain] secret-tool is not installed — install libsecret-tools (sudo apt install libsecret-tools), ' +
  'or set the relevant EASYHUB_*/PROVIDER_API_KEY environment variable instead';

// What secret-tool/libsecret/D-Bus print when there is no provider at all:
// libsecret missing from the loader, no D-Bus session bus to talk to, or no
// service owning org.freedesktop.secrets. Anything else is NOT matched.
const NO_PROVIDER_STDERR = new RegExp(
  [
    'error while loading shared libraries: libsecret',
    'libsecret-1\\.so[^\\n]*cannot open shared object',
    'org\\.freedesktop\\.DBus\\.Error\\.ServiceUnknown',
    'org\\.freedesktop\\.DBus\\.Error\\.NameHasNoOwner',
    'org\\.freedesktop\\.DBus\\.Error\\.NoServer',
    'org\\.freedesktop\\.secrets was not provided by any \\.service files',
    'name org\\.freedesktop\\.secrets (?:is not|has no owner)',
    'Cannot autolaunch D-Bus without X11',
    'Unable to autolaunch a dbus-daemon without a \\$DISPLAY',
    'Failed to execute child process .{0,6}dbus-launch',
    'Could not connect: (?:No such file or directory|Connection refused)',
    'Failed to connect to (?:socket|bus)[^\\n]*(?:No such file or directory|Connection refused)',
    'Error (?:connecting|spawning command line)[^\\n]*dbus',
    'Cannot spawn a message bus',
  ].join('|'),
  'i'
);

function secretToolHint() {
  return (
    'install libsecret-tools (it provides secret-tool) and run a Secret Service provider such as ' +
    'gnome-keyring or KeePassXC, or set the relevant EASYHUB_*/PROVIDER_API_KEY environment variable instead' +
    (isWSL() ? ' (WSL usually has no Secret Service; the environment variable is the reliable route)' : '')
  );
}

function secretToolEnv() {
  const passthroughKeys = [
    'PATH',
    'HOME',
    'USER',
    'LOGNAME',
    'LANG',
    'LC_ALL',
    'TMPDIR',
    'TMP',
    'TEMP',
    'DISPLAY',
    'DBUS_SESSION_BUS_ADDRESS',
    'XDG_RUNTIME_DIR',
    'XDG_CURRENT_DESKTOP',
    'XDG_DATA_DIRS',
  ];
  const env = {};
  for (const key of passthroughKeys) {
    if (process.env[key] !== undefined) env[key] = process.env[key];
  }
  return env;
}

function keyringUnavailable(message) {
  return Object.assign(new Error(message), { code: KEYRING_UNAVAILABLE });
}

// Bounded, non-prompting availability probe: `secret-tool --version` never
// touches the keyring. Resolves true only when the spawn itself reports ENOENT;
// an existing tool, a timeout or any other failure is "not confirmed missing".
function secretToolMissing() {
  return new Promise((resolve) => {
    let child;
    try {
      child = childProcess.spawn('secret-tool', ['--version'], {
        env: secretToolEnv(),
        stdio: ['ignore', 'ignore', 'ignore'],
        shell: false,
        windowsHide: true,
      });
    } catch (error) {
      resolve(error?.code === 'ENOENT');
      return;
    }
    const timer = setTimeout(() => {
      try {
        child.kill('SIGKILL');
      } catch {}
      resolve(false);
    }, 2000);
    child.once('error', (error) => {
      clearTimeout(timer);
      resolve(error?.code === 'ENOENT');
    });
    child.once('close', () => {
      clearTimeout(timer);
      resolve(false);
    });
  });
}

// gdbus prints the (ao, ao) reply as `([objectpath '/…/7'], @ao [])`.
function parseSearchItems(out) {
  const array = '(@ao \\[\\s*\\]|\\[[^\\]]*\\])';
  const m = new RegExp(`^\\(\\s*${array}\\s*,\\s*${array}\\s*\\)$`).exec(String(out).trim());
  if (!m) return null;
  const paths = (text) => [...text.matchAll(/'(\/org\/freedesktop\/secrets\/collection\/[^']+)'/g)].map((x) => x[1]);
  return { unlocked: paths(m[1]), locked: paths(m[2]) };
}

// `secret-tool search --all` prints attribute.* lines on stderr and the rest on stdout (observed on GNOME), so it only discovers
// account names; values come from per-account `lookup`.
function parseSecretToolSearchAccounts(stdout, stderr) {
  const text = `${String(stdout || '')}\n${String(stderr || '')}`;
  const accounts = new Set();
  let attributeLines = 0;
  let items = 0;
  for (const line of text.split(/\r?\n/)) {
    if (/^\[\/.*\]$/.test(line)) items++;
    const m = line.match(/^attribute\.account = (.+)$/);
    if (m) {
      attributeLines++;
      accounts.add(m[1]);
    }
  }
  if (attributeLines !== items) {
    // A locked keyring answers the search with items but no attributes. Keep
    // the parse detail out of the UI-facing message.
    const error = new Error(LINUX_LOCKED_MESSAGE);
    error.detail = `secret-tool search returned ${items} item(s) but ${attributeLines} account attribute(s)`;
    throw error;
  }
  return [...accounts];
}

function secretToolFailure(action, r) {
  const detail = (r.stderr || '').trim() || `exit ${r.status}`;
  // User-facing text is fixed; the raw tool output only goes to the debug log.
  keychainDebug(`secret-tool ${action} failed`, detail);
  if (/locked|unlock|denied|dismissed|cancel|not authori[sz]ed|IsLocked/i.test(detail)) {
    return new Error(
      `[keychain] secret-tool ${action} failed: the keyring is locked or the unlock prompt was declined. ` +
        'Unlock your keyring and retry.'
    );
  }
  const message = `[keychain] secret-tool ${action} failed — ${secretToolHint()}`;
  // Only a recognised "no provider" report may fall back to the secrets file.
  // Anything else (storage error, unknown output) fails closed with this error.
  return NO_PROVIDER_STDERR.test(detail) ? keyringUnavailable(message) : new Error(message);
}

function createLinuxBackend({ service, timeoutMs, ttlMs, cache, fallback, platform, prewarmSlot }) {
  const prewarmTimeoutMs = Number(process.env.EASYHUB_KEYCHAIN_PREWARM_TIMEOUT_MS || 4000);
  const prewarmRetryMs = Number(process.env.EASYHUB_KEYCHAIN_RETRY_MS || 5000);
  // An explicit "Unlock keyring" waits on the user typing a password.
  const interactiveTimeoutMs = Number(process.env.EASYHUB_KEYCHAIN_INTERACTIVE_TIMEOUT_MS || 120000);
  // A window-focus re-check skips the TTL but not this floor (focus can flap).
  const recheckMinMs = Number(process.env.EASYHUB_KEYCHAIN_RECHECK_MIN_MS || 2000);
  const snapshotTtlMs = Number(process.env.EASYHUB_KEYCHAIN_SNAPSHOT_TTL_MS || 45000);

  let loadedUntil = 0;
  let lastFailureAt = 0;
  let prewarmInFlight = false;
  let snapshotAt = 0;
  let snapshotChanged = false;
  let bgTimer = null;
  let bgAttempt = 0;
  let interactiveUnlock = false;
  let prewarmInteractive = false;
  let gdbusMissing = false;
  const recoveryListeners = new Set();
  let statusState = { state: 'unknown', message: '' };

  function secretToolCheck(r) {
    if (r.error?.code === 'ENOENT') {
      throw keyringUnavailable(SECRET_TOOL_MISSING_MESSAGE);
    }
    if (r.error?.code === 'ETIMEDOUT') {
      throw new Error(
        `[keychain] secret-tool timed out after ${r.error.timeoutMs || timeoutMs}ms — the keyring is locked or its unlock prompt ` +
          'was not answered. Unlock your keyring (e.g. log in again or open Passwords and Keys) and retry.'
      );
    }
    if (r.error) {
      // Not ENOENT: an unknown start failure (EACCES, resource limits) is not
      // proof that no provider exists, so it fails closed instead of falling back.
      keychainDebug('secret-tool failed to start', r.error.message);
      throw new Error(
        '[keychain] secret-tool could not be started — check that libsecret-tools is installed and a Secret Service is running'
      );
    }
    return r;
  }

  function secretTool(args, input) {
    return secretToolCheck(
      childProcess.spawnSync('secret-tool', args, {
        env: secretToolEnv(),
        input: input ?? '',
        stdio: ['pipe', 'pipe', 'pipe'],
        timeout: timeoutMs,
        encoding: 'utf8',
        windowsHide: true,
      })
    );
  }

  // Non-blocking variant: the daemon event loop keeps running while a locked
  // keyring waits on its unlock prompt; the child is killed at the same bound.
  function secretToolAsync(args, input, callTimeoutMs = timeoutMs) {
    return new Promise((resolve, reject) => {
      let child;
      try {
        child = childProcess.spawn('secret-tool', args, {
          env: secretToolEnv(),
          stdio: ['pipe', 'pipe', 'pipe'],
          shell: false,
          windowsHide: true,
        });
      } catch (error) {
        reject(error);
        return;
      }
      let stdout = '';
      let stderr = '';
      let settled = false;
      const done = (r) => {
        if (settled) return;
        settled = true;
        clearTimeout(timer);
        try {
          resolve(secretToolCheck(r));
        } catch (error) {
          reject(error);
        }
      };
      const timer = setTimeout(() => {
        done({
          status: null,
          stdout,
          stderr,
          error: Object.assign(new Error('timeout'), { code: 'ETIMEDOUT', timeoutMs: callTimeoutMs }),
        });
        try {
          child.kill('SIGKILL');
        } catch {}
      }, callTimeoutMs);
      child.stdout.setEncoding('utf8');
      child.stderr.setEncoding('utf8');
      child.stdout.on('data', (chunk) => {
        stdout += chunk;
      });
      child.stderr.on('data', (chunk) => {
        stderr += chunk;
      });
      child.once('error', (error) => done({ status: null, stdout, stderr, error }));
      child.once('close', (status) => done({ status, stdout, stderr, error: null }));
      child.stdin.on('error', () => {
        /* child exited early — close reports it */
      });
      child.stdin.end(input ?? '');
    });
  }

  /** One bounded gdbus method call; resolves { ok, out, err } (never rejects). */
  function gdbusCall(objectPath, method, args = []) {
    return new Promise((resolve) => {
      let child;
      try {
        child = childProcess.spawn(
          'gdbus',
          ['call', '--session', '--dest', SECRETS_DEST, '--object-path', objectPath, '--method', method, ...args],
          { env: secretToolEnv(), stdio: ['ignore', 'pipe', 'pipe'], shell: false, windowsHide: true }
        );
      } catch {
        resolve({ ok: false, out: '', err: '' });
        return;
      }
      let stdout = '';
      let stderr = '';
      let settled = false;
      const done = (ok) => {
        if (settled) return;
        settled = true;
        clearTimeout(timer);
        resolve({ ok, out: stdout, err: stderr });
      };
      const timer = setTimeout(() => {
        try {
          child.kill('SIGKILL');
        } catch {}
        done(false);
      }, 2000);
      child.stdout.setEncoding('utf8');
      child.stdout.on('data', (chunk) => {
        stdout += chunk;
      });
      child.stderr.setEncoding('utf8');
      child.stderr.on('data', (chunk) => {
        stderr += chunk;
      });
      child.once('error', (error) => {
        if (error?.code === 'ENOENT') gdbusMissing = true;
        done(false);
      });
      child.once('close', (status) => done(status === 0));
    });
  }

  /** EasyHub's items by lock state, or null when the service cannot be asked. */
  async function searchEasyHubItems() {
    const r = await gdbusCall(SECRETS_ROOT, `${SECRET_SERVICE_IFACE}.SearchItems`, [`{'service': '${service}'}`]);
    return r.ok ? parseSearchItems(r.out) : null;
  }

  // An item's attributes are readable without unlocking its collection.
  // Resolves the account name, '' for an item that vanished since the search
  // (a keyring can list a just-deleted item), null when the call itself failed.
  async function itemAccount(objectPath) {
    const r = await gdbusCall(objectPath, 'org.freedesktop.DBus.Properties.Get', [SECRET_ITEM_IFACE, 'Attributes']);
    if (!r.ok) return /does not exist|UnknownObject|No such (object|item)/i.test(r.err) ? '' : null;
    const m = /'account':\s*'((?:[^'\\]|\\.)*)'/.exec(r.out);
    return m ? m[1].replace(/\\(.)/g, '$1') : '';
  }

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
    if (bgTimer || statusState.state === 'missing' || gdbusMissing) return;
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
