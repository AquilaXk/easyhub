'use strict';

const fs = require('node:fs');
const path = require('node:path');
const { KEYRING_UNAVAILABLE, keychainDebug, secretsDir, writeOwnerOnlyAtomicSync } = require('./common.cjs');

// Linux fallback file: without a usable keychain provider (headless SSH host, WSL) a secret lives in `<dataDir>/secrets/<account>.secret`,
// one owner-only (0600) file per account in an owner-only (0700) directory, written atomically. A read re-verifies that layout and
// treats a store that fails it as absent. A locked keyring is not such a host. The keychain is tried first and wins when it has the
// account; a later save into an available keychain supersedes and removes the file value.

function fallbackFile(account) {
  return path.join(secretsDir(), `${encodeURIComponent(account)}.secret`);
}

function unsafeFallback(message, kind) {
  return Object.assign(new Error(message), { code: 'EUNSAFE', ...(kind ? { kind } : {}) });
}

// Owner and mode bits are POSIX: without getuid (Windows) there is nothing to compare.
function ownedByUser(stat) {
  return typeof process.getuid !== 'function' || stat.uid === process.getuid();
}

function groupOrOtherAccessible(stat) {
  return typeof process.getuid === 'function' && (stat.mode & 0o077) !== 0;
}

function unsafeKind(stat, directory) {
  if (directory ? !stat.isDirectory() : !stat.isFile()) return 'type';
  if (!ownedByUser(stat)) return 'owner';
  return groupOrOtherAccessible(stat) ? 'permissions' : null;
}

function fallbackDir({ create = false, requirePrivate = false } = {}) {
  const dir = secretsDir();
  let before;
  try {
    before = fs.lstatSync(dir);
  } catch (error) {
    if (error?.code !== 'ENOENT') throw error;
    if (!create) return null;
    fs.mkdirSync(path.dirname(dir), { recursive: true, mode: 0o700 });
    fs.mkdirSync(dir, { mode: 0o700 });
    before = fs.lstatSync(dir);
  }
  const kind = unsafeKind(before, true);
  if (kind && (kind !== 'permissions' || requirePrivate)) {
    throw unsafeFallback('the secrets directory is not a private directory owned by this user', kind);
  }
  if (create) {
    fs.chmodSync(dir, 0o700);
    // The chmod must have hit the directory that was verified, not a swapped-in link.
    const after = fs.lstatSync(dir);
    if (!after.isDirectory() || after.ino !== before.ino || after.dev !== before.dev) {
      throw unsafeFallback('the secrets directory changed while it was being secured');
    }
  }
  return dir;
}

function createFallbackStore({ platform, cache }) {
  function usesFallback(error) {
    return platform() === 'linux' && error?.code === KEYRING_UNAVAILABLE;
  }

  function get(account) {
    if (platform() !== 'linux') return null;
    if (fallbackDir({ requirePrivate: true }) === null) return null;
    const { O_RDONLY, O_NOFOLLOW = 0, O_NONBLOCK = 0 } = fs.constants;
    let descriptor;
    try {
      descriptor = fs.openSync(fallbackFile(account), O_RDONLY | O_NOFOLLOW | O_NONBLOCK);
    } catch (error) {
      if (error?.code === 'ENOENT') return null;
      if (error?.code === 'ELOOP') {
        throw unsafeFallback('the secret file is a symbolic link, not a private file', 'type');
      }
      throw error;
    }
    try {
      const kind = unsafeKind(fs.fstatSync(descriptor), false);
      if (kind) throw unsafeFallback('the secret file is not a private regular file owned by this user', kind);
      return fs.readFileSync(descriptor, 'utf8') || null;
    } finally {
      fs.closeSync(descriptor);
    }
  }

  function unsafeStore() {
    if (platform() !== 'linux') return null;
    const dir = secretsDir();
    let value = null;
    try {
      if (fallbackDir({ requirePrivate: true }) !== null) {
        for (const name of fs.readdirSync(dir)) {
          if (!name.endsWith('.secret')) continue;
          const kind = unsafeKind(fs.lstatSync(path.join(dir, name)), false);
          if (kind) {
            value = { dir, kind };
            break;
          }
        }
      }
    } catch (error) {
      if (error?.code === 'EUNSAFE') value = { dir, kind: error.kind };
    }
    return value;
  }

  /** Whether a read of `account` would be served by the Linux fallback file: the
   *  file exists and the keychain does not hold the account. */
  function hasFallbackSecret(account) {
    // A read prefers the keychain: a value it holds (cached) wins over the file.
    if (cache.get(account) != null) return false;
    try {
      return get(account) != null;
    } catch {
      return false;
    }
  }

  // For a keychain that threw: an unreadable fallback must not mask that error.
  function getQuiet(account) {
    try {
      return get(account);
    } catch {
      return null;
    }
  }

  function set(account, value, keychainError) {
    try {
      const dir = fallbackDir({ create: true });
      writeOwnerOnlyAtomicSync(path.join(dir, path.basename(fallbackFile(account))), value);
    } catch (error) {
      // The message carries the filesystem error only, never the value.
      const reason = error?.code || 'unknown error';
      throw Object.assign(
        new Error(`${keychainError.message}\n  The private secrets file could not be written either: ${reason}`),
        { cause: error }
      );
    }
  }

  function remove(account) {
    if (platform() !== 'linux') return;
    if (fallbackDir() === null) return;
    try {
      fs.unlinkSync(fallbackFile(account));
    } catch (error) {
      if (error?.code !== 'ENOENT') throw error;
    }
  }

  // After a save into the keychain: the file value is now stale. Best effort —
  // the keychain write already succeeded.
  function supersede(account) {
    try {
      remove(account);
    } catch (error) {
      keychainDebug('could not remove superseded fallback secret', error?.message);
    }
  }

  return {
    usesFallback,
    get,
    getQuiet,
    set,
    remove,
    supersede,
    hasFallbackSecret,
    unsafeStore,
  };
}

module.exports = { createFallbackStore };
