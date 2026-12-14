import { AGENT_PROVIDER_ENV } from '../provider-api-key.mjs';

export const SECRET_ACCOUNTS = Object.freeze({
  agentApiKey: (provider) => `agent.${provider}.apiKey`,
  openaiUsageSessionKey: 'agent.openai.usageSessionKey',
});

function envKeyFor(account) {
  // 'agent.openai.apiKey' → 'EASYHUB_AGENT_OPENAI_APIKEY'
  return `EASYHUB_${account.replace(/[.\s]+/g, '_').toUpperCase()}`;
}

function saveSecretError(account, err) {
  const envKey = envKeyFor(account);
  const agentMatch = String(account || '').match(/^agent\.([^.]+)\.apiKey$/);
  const stdEnv = agentMatch ? AGENT_PROVIDER_ENV[agentMatch[1]] : null;
  const envHint = stdEnv ? `${stdEnv} (or ${envKey})` : envKey;
  const e = new Error(
    `[config] could not save secret to the OS keychain: ${err?.message ? err.message : err}\n` +
      `  Set the ${envHint} environment variable instead — the runtime reads it directly.`
  );
  e.cause = err;
  return e;
}

export function createConfigSecrets({ keychain, marker }) {
  const {
    getSecret: rawGetSecret,
    setSecret: rawSetSecret,
    deleteSecret: rawDeleteSecret,
    hasSecret: rawHasSecret,
    hasFallbackSecret: rawHasFallbackSecret,
    setSecretAsync: rawSetSecretAsyncImpl,
    deleteSecretAsync: rawDeleteSecretAsyncImpl,
    keychainStatus: rawKeychainStatus,
    retryKeychain: rawRetryKeychain,
    refreshKeychainStatus: rawRefreshKeychainStatus,
    onKeychainRecovered: rawOnKeychainRecovered,
  } = keychain;
  const rawSetSecretAsync = rawSetSecretAsyncImpl ?? (async (account, value) => rawSetSecret(account, value));
  const rawDeleteSecretAsync = rawDeleteSecretAsyncImpl ?? (async (account) => rawDeleteSecret(account));

  // Read order: ENV EASYHUB_<UPPER_SNAKE> → OS keychain → Linux fallback secrets
  // file (read by rawGetSecret when the keychain has nothing) → null.
  function readSecret(account) {
    const envVal = process.env[envKeyFor(account)];
    if (envVal) return envVal;
    try {
      marker.syncSecretsMarkerIfMoved();
      return rawGetSecret(account);
    } catch {
      return null;
    }
  }

  function getOpenAIUsageSessionKey() {
    return (
      process.env.OPENAI_USAGE_SESSION_KEY ||
      process.env.OPENAI_DASHBOARD_SESSION_KEY ||
      process.env.OPENAI_SESSION_KEY ||
      process.env.EASYHUB_OPENAI_USAGE_SESSION_KEY ||
      readSecret(SECRET_ACCOUNTS.openaiUsageSessionKey)
    );
  }

  function saveSecret(account, value) {
    try {
      rawSetSecret(account, value);
    } catch (err) {
      throw saveSecretError(account, err);
    }
    marker.publishSecretChange(account);
  }

  async function saveSecretAsync(account, value) {
    try {
      await rawSetSecretAsync(account, value);
    } catch (err) {
      throw saveSecretError(account, err);
    }
    await marker.publishSecretChangeAsync(account);
  }

  function deleteSecret(account) {
    rawDeleteSecret(account);
    marker.publishSecretChange(account, true);
  }

  async function deleteSecretAsync(account) {
    await rawDeleteSecretAsync(account);
    await marker.publishSecretChangeAsync(account, true);
  }

  /**
   * The keychain as a credential store for modules that keep their own secrets
   * in it (MCP OAuth tokens and client secrets, Gmail app passwords). Calls
   * reach the keychain module at call time.
   */
  const keychainSecretStore = Object.freeze({
    getSecretAsync(account) {
      marker.syncSecretsMarkerIfMoved();
      return keychain.getSecretAsync(account);
    },
    invalidateSecretCache: (account) => keychain.invalidateSecretCache?.(account),
    async setSecretAsync(account, value, { announce = true } = {}) {
      await keychain.setSecretAsync(account, value);
      if (announce) await marker.publishSecretChangeAsync(account);
    },
    async deleteSecretAsync(account, { announce = true } = {}) {
      await keychain.deleteSecretAsync(account);
      if (announce) await marker.publishSecretChangeAsync(account, true);
    },
  });

  function announceStoredStateChange(key) {
    marker.publishSecretChange(`#${key}`);
  }

  async function retryKeychain(options) {
    return typeof rawRetryKeychain === 'function' ? await rawRetryKeychain(options) : false;
  }

  async function refreshKeychainStatus(options) {
    return typeof rawRefreshKeychainStatus === 'function' ? (await rawRefreshKeychainStatus(options)) === true : false;
  }

  function onKeychainRecovered(listener) {
    return typeof rawOnKeychainRecovered === 'function' ? rawOnKeychainRecovered(listener) : () => {};
  }

  function getKeychainStatus() {
    return typeof rawKeychainStatus === 'function' ? rawKeychainStatus() : { state: 'unknown', message: '' };
  }

  function hasStoredSecret(account) {
    try {
      marker.syncSecretsMarkerIfMoved();
      if (typeof rawHasSecret === 'function') return !!rawHasSecret(account);
      return !!rawGetSecret(account);
    } catch {
      return false;
    }
  }

  function isFallbackSecret(account) {
    return typeof rawHasFallbackSecret === 'function' ? !!rawHasFallbackSecret(account) : false;
  }

  return {
    getOpenAIUsageSessionKey,
    saveSecret,
    saveSecretAsync,
    deleteSecret,
    deleteSecretAsync,
    keychainSecretStore,
    announceStoredStateChange,
    retryKeychain,
    refreshKeychainStatus,
    onKeychainRecovered,
    getKeychainStatus,
    hasStoredSecret,
    isFallbackSecret,
  };
}
