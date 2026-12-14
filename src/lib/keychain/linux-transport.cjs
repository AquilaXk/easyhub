'use strict';

const childProcess = require('node:child_process');
const { KEYRING_UNAVAILABLE, isWSL, keychainDebug } = require('./common.cjs');

// linux/WSL: secret-tool and gdbus transport helpers. Items carry the
// attributes service and account, as earlier keytar-based builds wrote them.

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

function createLinuxTransport({ service, timeoutMs }) {
  let gdbusMissing = false;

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

  return {
    secretTool,
    secretToolAsync,
    searchEasyHubItems,
    itemAccount,
    isGdbusMissing: () => gdbusMissing,
  };
}

module.exports = {
  LINUX_LOCKED_MESSAGE,
  LINUX_UNREACHABLE_MESSAGE,
  SECRET_TOOL_MISSING_MESSAGE,
  keyringUnavailable,
  secretToolMissing,
  parseSecretToolSearchAccounts,
  secretToolFailure,
  createLinuxTransport,
};
