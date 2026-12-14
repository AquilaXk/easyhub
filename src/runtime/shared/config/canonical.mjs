import { join } from 'node:path';
import { hasOwn, isPlainObject } from '../object.mjs';
import { resolvePluginData } from '../plugin-paths.mjs';

export const GENERATED_KEY = '_generated';

// Marker of the one-time "defaults live in code" separation (see
// defaults-separation.mjs). A file created by this code is born separated, so
// the first write into an empty config stamps the current version.
export const DEFAULTS_VERSION = 2;
export const DEFAULTS_VERSION_KEY = 'defaultsVersion';

// Resolved per call: the pristine-execution boundary retargets
// EASYHUB_resolvePluginData() at runtime, so an import-time capture would write into the
// wrong data dir.
export function configPath() {
  return join(resolvePluginData(), 'easyhub-config.json');
}

export function isFreshConfig(root) {
  return !isPlainObject(root) || Object.keys(root).length === 0;
}

export function withFreshDefaultsVersion(fresh, root) {
  if (fresh && isPlainObject(root) && !hasOwn(root, DEFAULTS_VERSION_KEY)) {
    root[DEFAULTS_VERSION_KEY] = DEFAULTS_VERSION;
  }
  return root;
}

// Canonical on-disk channel shape. Schedules live in the scheduler DB and
// prompt injection moved to runtime hooks, so neither belongs in config.
export function canonicalizeStoredChannelsConfig(value = {}) {
  const next = isPlainObject(value) ? { ...value } : {};
  delete next.promptInjection;
  delete next.schedules;
  return next;
}

export function canonicalizeUnifiedConfig(value = {}) {
  const next = isPlainObject(value) ? { ...value } : {};
  const hadAgent = isPlainObject(next.agent);
  const agent = hadAgent ? { ...next.agent } : {};

  delete agent.outputStyle;
  for (const key of ['autoClear', 'compaction', 'shell']) delete next[key];
  delete next.mcpServers;
  delete agent.search;
  delete agent.capabilities;

  const modules = isPlainObject(agent.modules) ? { ...agent.modules } : {};
  if (hasOwn(modules, 'memory')) {
    delete modules.memory;
    agent.modules = modules;
  }

  if (isPlainObject(next.memory)) {
    const memory = { ...next.memory };
    const user = isPlainObject(memory.user) ? { ...memory.user } : {};
    delete user.title;
    if (Object.keys(user).length) memory.user = user;
    else delete memory.user;
    delete memory.enabled;
    if (Object.keys(memory).length) next.memory = memory;
    else delete next.memory;
  }

  if (isPlainObject(next.channels)) {
    next.channels = canonicalizeStoredChannelsConfig(next.channels);
  }
  // Both sections are retired. `search` had only a fixed timeout that the
  // runtime now owns, while `capabilities.homeAccess` never had a live path
  // consumer or settings writer. Do not keep inert user-facing config.
  delete next.search;
  delete next.capabilities;
  if (hadAgent || Object.keys(agent).length) next.agent = agent;
  return next;
}

export function stripGeneratedMarker(data) {
  if (!isPlainObject(data) || !hasOwn(data, GENERATED_KEY)) return data;
  const { [GENERATED_KEY]: _generated, ...rest } = data;
  return rest;
}
