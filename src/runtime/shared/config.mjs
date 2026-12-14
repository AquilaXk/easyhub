import { createRequire } from 'node:module';
import { bumpConfigInputEpoch } from './config-epoch.mjs';
import {
  canonicalizeStoredChannelsConfig,
  configPath,
  DEFAULTS_VERSION,
  DEFAULTS_VERSION_KEY,
} from './config/canonical.mjs';
import { createConfigIo } from './config/io.mjs';
import { createConfigSecrets, SECRET_ACCOUNTS } from './config/secrets.mjs';
import { createSecretsMarker } from './config/secrets-marker.mjs';
import { configWatchDeps, createConfigWatcher } from './config/watch.mjs';
import {
  AGENT_PROVIDER_ENV,
  AGENT_PROVIDER_ENV_ALIASES,
  getAgentApiKey,
  setBeforeStoredKeyRead,
} from './provider-api-key.mjs';

export {
  AGENT_PROVIDER_ENV,
  AGENT_PROVIDER_ENV_ALIASES,
  canonicalizeStoredChannelsConfig,
  configPath,
  configWatchDeps,
  DEFAULTS_VERSION,
  DEFAULTS_VERSION_KEY,
  getAgentApiKey,
  SECRET_ACCOUNTS,
};

const _require = createRequire(import.meta.url);
const _keychain = _require('../../lib/keychain-cjs.cjs');
// Every secret write, deletion or invalidation (this process's own, or another
// process's applied through the change marker) moves the agent config inputs.
_keychain.onSecretsChanged?.(bumpConfigInputEpoch);

let _watcher = null;

const _io = createConfigIo({
  getWatcher: () => _watcher,
});

const _marker = createSecretsMarker({
  configPath,
  keychain: _keychain,
  onFoundChange: () => _watcher.announceFoundChange(),
  onNotifyChanged: () => _watcher.notifyConfigChanged(),
});

setBeforeStoredKeyRead(() => _marker.syncSecretsMarkerIfMoved());

_watcher = createConfigWatcher({
  configPath,
  dropReadCache: _io.dropConfigReadCache,
  invalidateReadCache: _io.invalidateConfigReadCache,
  syncSecretsMarker: _marker.syncSecretsMarker,
  consumeSecretsChangedSincePass: _marker.consumeChangedSincePass,
  ensureSecretsBaseline: _marker.ensureBaseline,
  prewarmSecrets: _keychain.prewarmSecrets,
  getCurrentFileKey: _io.currentConfigFileKey,
  setReadSeenConfig: _io.setReadSeenConfig,
  setInNotificationPass: _io.setInNotificationPass,
  scheduleTimer: (fn, ms) => setTimeout(fn, ms),
});

const _secrets = createConfigSecrets({
  keychain: _keychain,
  marker: _marker,
});

export const {
  invalidateConfigReadCache,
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
} = _io;

export const { secretChangeTokens } = _marker;

export const { configChangePassSettled, subscribeConfigChange } = _watcher;

export const {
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
} = _secrets;
