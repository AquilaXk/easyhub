'use strict';

const childProcess = require('node:child_process');
const { randomBytes } = require('node:crypto');
const fs = require('node:fs');
const path = require('node:path');
const { resolvePluginData } = require('../plugin-paths.cjs');

const SERVICE = 'easyhub';
const KEYRING_UNAVAILABLE = 'KEYRING_UNAVAILABLE';

// CommonJS module: cannot import the ESM src/runtime/shared/wsl.mjs, so inline an
// equivalent WSL check (process.platform reports 'linux' inside WSL).
function isWSL() {
  if (process.platform !== 'linux') return false;
  if (process.env.WSL_DISTRO_NAME || process.env.WSL_INTEROP) return true;
  try {
    return /microsoft|wsl/i.test(fs.readFileSync('/proc/version', 'utf8'));
  } catch {
    return false;
  }
}

function runSync(cmd, args, opts) {
  // windowsHide and piped stdio keep powershell.exe from opening a console window.
  // Default opts go BEFORE the spread so callers can still override.
  return childProcess.spawnSync(cmd, args, {
    encoding: 'utf8',
    shell: false,
    windowsHide: true,
    stdio: ['ignore', 'pipe', 'pipe'],
    ...opts,
  });
}

function secretsDir() {
  return path.join(resolvePluginData(), 'secrets');
}

function writeOwnerOnlyAtomicSync(file, text) {
  const dir = path.dirname(file);
  fs.mkdirSync(dir, { recursive: true, mode: 0o700 });
  const temporary = path.join(
    dir,
    `${path.basename(file)}.easyhub-tmp-${process.pid}-${randomBytes(4).toString('hex')}`
  );
  let descriptor = null;
  try {
    descriptor = fs.openSync(temporary, 'wx', 0o600);
    fs.writeFileSync(descriptor, String(text), 'utf8');
    fs.fsyncSync(descriptor);
    fs.closeSync(descriptor);
    descriptor = null;
    fs.renameSync(temporary, file);
    try {
      fs.chmodSync(file, 0o600);
    } catch {}
    try {
      const directoryDescriptor = fs.openSync(dir, 'r');
      try {
        fs.fsyncSync(directoryDescriptor);
      } finally {
        fs.closeSync(directoryDescriptor);
      }
    } catch {}
  } catch (error) {
    if (descriptor !== null) {
      try {
        fs.closeSync(descriptor);
      } catch {}
    }
    try {
      fs.rmSync(temporary, { force: true });
    } catch {}
    throw error;
  }
}

// The desktop's toast for a failing secret store, raised once per process
// (src/runtime/shared/desktop-notice-host.mjs). This CommonJS module cannot
// import that ESM file, so it reaches the registry the file shares globally.
function noticeSecretStoreFailure() {
  globalThis[Symbol.for('easyhub.desktopNoticeHost.v1')]?.raise?.('secret-storage', 'secret-storage-failed');
}

// Raw tool output (stderr) may carry paths or service internals; keep it out of
// user-facing errors and print it only when explicitly debugging. Secrets are
// never part of it: they travel on stdin only.
function keychainDebug(what, detail) {
  if (process.env.EASYHUB_KEYCHAIN_DEBUG) console.error(`[keychain:debug] ${what}: ${String(detail).slice(0, 500)}`);
}

module.exports = {
  SERVICE,
  KEYRING_UNAVAILABLE,
  isWSL,
  runSync,
  secretsDir,
  writeOwnerOnlyAtomicSync,
  noticeSecretStoreFailure,
  keychainDebug,
};
