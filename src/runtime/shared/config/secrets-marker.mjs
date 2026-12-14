import { randomUUID } from 'node:crypto';
import { mkdirSync, readFileSync, statSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { parseJsonText, updateJsonAtomic, updateJsonAtomicSync } from '../atomic-file.mjs';
import { isPlainObject } from '../object.mjs';

export const SECRETS_MARKER_FILE = 'easyhub-secrets-changed.json';
const SECRET_DELETED_KEY = '#deleted';

function secretsMarkerStat(filePath) {
  try {
    const stat = statSync(filePath);
    return `${stat.mtimeMs}:${stat.size}:${stat.ino}`;
  } catch {
    return 'missing';
  }
}

const secretChangeToken = () => `${process.pid}:${Date.now()}:${randomUUID()}`;

function withSecretChange(marker, account, token, deleted) {
  const next = { ...(isPlainObject(marker) ? marker : {}) };
  if (deleted) {
    delete next[account];
    next[SECRET_DELETED_KEY] = token;
  } else {
    next[account] = token;
  }
  return next;
}

const secretMarkerFailure = (err) =>
  process.stderr.write(`[config] secret change marker write failed: ${err?.message || err}\n`);

export function createSecretsMarker({ configPath, keychain, onFoundChange, onNotifyChanged }) {
  let secretsSeen = null;
  let secretsSeenPath = '';
  let markerStat = '';
  // A read applied another process's secret change before the listener pass did.
  let changedSincePass = false;

  function secretsMarkerPath() {
    return join(dirname(configPath()), SECRETS_MARKER_FILE);
  }

  function readSecretsMarker() {
    try {
      const parsed = parseJsonText(readFileSync(secretsMarkerPath(), 'utf8'));
      return isPlainObject(parsed) ? parsed : {};
    } catch {
      return {};
    }
  }

  /** Apply marker entries this process has not seen; answers the changed accounts. */
  function syncSecretsMarker() {
    const filePath = secretsMarkerPath();
    if (secretsSeenPath !== filePath) {
      secretsSeen = null;
      secretsSeenPath = filePath;
    }
    markerStat = secretsMarkerStat(filePath);
    const marker = readSecretsMarker();
    if (secretsSeen === null) {
      secretsSeen = marker;
      return [];
    }
    const seen = secretsSeen;
    const changed = [...new Set([...Object.keys(seen), ...Object.keys(marker)])].filter(
      (account) => seen[account] !== marker[account]
    );
    secretsSeen = marker;
    if (changed.includes(SECRET_DELETED_KEY)) keychain.invalidateSecretCache?.();
    else for (const account of changed) if (!account.startsWith('#')) keychain.invalidateSecretCache?.(account);
    return changed;
  }

  function syncSecretsMarkerIfMoved() {
    if (secretsSeen !== null && secretsSeenPath === secretsMarkerPath()) {
      if (secretsMarkerStat(secretsSeenPath) === markerStat) return;
    }
    if (!syncSecretsMarker().length) return;
    changedSincePass = true;
    onFoundChange();
  }

  function consumeChangedSincePass() {
    const had = changedSincePass;
    changedSincePass = false;
    return had;
  }

  function ensureBaseline() {
    if (secretsSeen === null) syncSecretsMarker();
  }

  /** account -> token of the last change of that secret this process has
   *  applied (its own writes and other processes'). Values are never included. */
  function secretChangeTokens() {
    ensureBaseline();
    return { ...secretsSeen };
  }

  function beginSecretChange() {
    // Other processes' changes are applied first, so recording our own token
    // never absorbs theirs unapplied.
    syncSecretsMarker();
    return secretChangeToken();
  }

  function finishSecretChange(account, token, deleted) {
    // This process already holds the new value (the keychain module updated its
    // cache), so its own change is recorded as applied.
    secretsSeen = withSecretChange(secretsSeen, account, token, deleted);
    markerStat = secretsMarkerStat(secretsMarkerPath());
    onNotifyChanged();
  }

  // Never throws: the secret itself is already stored; a marker that could not
  // be written is reported and only delays what other processes see.
  function publishSecretChange(account, deleted = false) {
    const token = beginSecretChange();
    try {
      mkdirSync(dirname(secretsMarkerPath()), { recursive: true, mode: 0o700 });
      updateJsonAtomicSync(secretsMarkerPath(), (marker) => withSecretChange(marker, account, token, deleted), {
        mode: 0o600,
      });
    } catch (err) {
      secretMarkerFailure(err);
    }
    finishSecretChange(account, token, deleted);
  }

  async function publishSecretChangeAsync(account, deleted = false) {
    const token = beginSecretChange();
    try {
      mkdirSync(dirname(secretsMarkerPath()), { recursive: true, mode: 0o700 });
      await updateJsonAtomic(secretsMarkerPath(), (marker) => withSecretChange(marker, account, token, deleted), {
        mode: 0o600,
      });
    } catch (err) {
      secretMarkerFailure(err);
    }
    finishSecretChange(account, token, deleted);
  }

  return {
    syncSecretsMarker,
    syncSecretsMarkerIfMoved,
    consumeChangedSincePass,
    ensureBaseline,
    secretChangeTokens,
    publishSecretChange,
    publishSecretChangeAsync,
  };
}
