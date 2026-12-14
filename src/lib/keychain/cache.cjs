'use strict';

function createSecretCache({ service, ttlMs, onInvalidateAccount }) {
  /** @type {Map<string, {value: string | null, expiresAt: number}>} */
  const entries = new Map();
  const generations = new Map();
  let epoch = 0;
  const listeners = new Set();

  function noteSecretsChanged() {
    for (const listener of [...listeners]) {
      try {
        listener();
      } catch {}
    }
  }

  /** `listener()` runs inside the change; it must only note it, never read. */
  function onSecretsChanged(listener) {
    listeners.add(listener);
    return () => listeners.delete(listener);
  }

  function get(account) {
    const key = `${service}\0${account}`;
    const entry = entries.get(key);
    if (!entry) return undefined;
    if (entry.expiresAt <= Date.now()) {
      entries.delete(key);
      return undefined;
    }
    return entry.value;
  }

  function store(account, value) {
    if (ttlMs === 0) return;
    entries.set(`${service}\0${account}`, {
      value,
      expiresAt: ttlMs === Number.POSITIVE_INFINITY ? Number.POSITIVE_INFINITY : Date.now() + ttlMs,
    });
  }

  function set(account, value) {
    if (value != null) store(account, value);
  }

  // macOS only: a read that found nothing is remembered too, so repeated config
  // loads do not respawn security(1) for an account that holds nothing.
  function miss(account) {
    store(account, null);
  }

  function invalidate(account) {
    entries.delete(`${service}\0${account}`);
    onInvalidateAccount?.(account);
    generations.set(account, (generations.get(account) || 0) + 1);
    noteSecretsChanged();
  }

  function clearAll() {
    entries.clear();
    generations.clear();
    epoch += 1;
    noteSecretsChanged();
  }

  function generationOf(account) {
    return generations.get(account) || 0;
  }

  function snapshotGenerations() {
    return new Map(generations);
  }

  function getEpoch() {
    return epoch;
  }

  function keys() {
    return [...entries.keys()];
  }

  function deleteKey(key) {
    entries.delete(key);
  }

  return {
    get,
    store,
    set,
    miss,
    invalidate,
    clearAll,
    generationOf,
    snapshotGenerations,
    getEpoch,
    keys,
    deleteKey,
    onSecretsChanged,
    noteSecretsChanged,
  };
}

module.exports = { createSecretCache };
