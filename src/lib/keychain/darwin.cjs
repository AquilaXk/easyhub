'use strict';

const childProcess = require('node:child_process');
const { runSync } = require('./common.cjs');

// errSecItemNotFound: the keychain answered that the account holds nothing.
const DARWIN_NOT_FOUND = 44;

function createDarwinBackend({ service, timeoutMs, ttlMs, cache }) {
  function darwinRun(args) {
    const r = runSync('security', args, { timeout: timeoutMs });
    if (r.error && r.error.code === 'ETIMEDOUT') {
      throw new Error(`[keychain] security command timed out after ${timeoutMs}ms`);
    }
    return r;
  }

  // The one invocation every darwin read uses, sync or async, for the single
  // account asked about.
  const findArgs = (account) => ['find-generic-password', '-a', account, '-s', service, '-w'];

  function get(account) {
    const r = darwinRun(findArgs(account));
    if (r.status === 0) return r.stdout.trimEnd();
    if (r.status === DARWIN_NOT_FOUND) cache.miss(account);
    return null;
  }

  function spawnAsync(cmd, args) {
    return new Promise((resolve) => {
      let child;
      try {
        child = childProcess.spawn(cmd, args, {
          shell: false,
          windowsHide: true,
          stdio: ['ignore', 'pipe', 'pipe'],
          timeout: timeoutMs,
        });
      } catch (error) {
        resolve({ status: null, stdout: '', error });
        return;
      }
      let stdout = '';
      child.stdout.setEncoding('utf8');
      child.stdout.on('data', (chunk) => {
        stdout += chunk;
      });
      child.stderr.resume();
      child.once('error', (error) => resolve({ status: null, stdout, error }));
      child.once('close', (status) => resolve({ status, stdout, error: null }));
    });
  }

  async function readDarwin(account) {
    const generation = cache.generationOf(account);
    const epoch = cache.getEpoch();
    const r = await spawnAsync('security', findArgs(account));
    if (cache.getEpoch() !== epoch || cache.generationOf(account) !== generation) return;
    if (r.error) return;
    const previous = cache.get(account);
    if (r.status === 0) cache.store(account, r.stdout.trimEnd());
    else if (r.status === DARWIN_NOT_FOUND) cache.miss(account);
    else return;
    if (cache.get(account) !== previous) cache.noteSecretsChanged();
  }

  let warmChain = Promise.resolve();

  // Reads exactly the accounts asked for that are not cached yet. Calls chain, so
  // a later call (the custom providers' keys) follows the earlier one.
  function prewarm(accounts) {
    if (ttlMs === 0) return warmChain;
    warmChain = warmChain.then(async () => {
      for (const account of accounts) {
        if (cache.get(account) !== undefined) continue;
        await readDarwin(account);
      }
    });
    return warmChain;
  }

  function set(account, value) {
    const r = darwinRun(['add-generic-password', '-a', account, '-s', service, '-w', value, '-U']);
    if (r.status !== 0) throw new Error(`[keychain] security set failed: ${r.stderr || r.stdout}`);
  }

  function remove(account) {
    const r = darwinRun(['delete-generic-password', '-a', account, '-s', service]);
    // Exit 44 is errSecItemNotFound: nothing stored, so nothing to delete.
    if (r.status !== 0 && r.status !== DARWIN_NOT_FOUND) {
      throw new Error(`[keychain] security delete failed: ${r.stderr || r.stdout}`);
    }
  }

  return {
    get,
    set,
    delete: remove,
    prewarm,
  };
}

module.exports = { createDarwinBackend };
