import { requireAllowedKeys } from '../../shared/capability-request';
import { requiredString } from '../../shared/scm-input';
import { hasControlCharacter } from '../ipc-control-chars';

const CUSTOM_PROVIDER_KEYS = new Set([
  'id',
  'name',
  'protocol',
  'baseURL',
  'media',
  'apiKey',
  'apiKeyEnv',
  'extraApiKeys',
  'models',
  'schemaVersion',
  'enabled',
  'auth',
  'discovery',
  'modelOverrides',
  'wires',
  'modelWires',
  'headers',
  'requestBody',
  'type',
]);
// Wires a custom OpenAI-compatible endpoint can serve (custom-provider-config.mjs).
const CUSTOM_WIRES = new Set(['chat', 'responses', 'messages']);
const CUSTOM_MODEL_KEYS = new Set(['id', 'name', 'contextWindow', 'maxOutputTokens']);
const CUSTOM_PROTOCOLS = new Set(['openai-chat', 'openai-responses', 'anthropic']);
const CUSTOM_MEDIA_KEYS = new Set(['imageGenerationBaseURL', 'imageEditBaseURL']);
const CUSTOM_DISCOVERY_KEYS = new Set(['newModelsHidden']);
const CUSTOM_OVERRIDE_KEYS = new Set([
  'manual',
  'hidden',
  'name',
  'contextWindow',
  'maxOutputTokens',
  'supportsVision',
  'supportsImageGeneration',
  'reasoning',
  'requestBody',
  'requestHeaders',
]);
const CUSTOM_REASONING_KEYS = new Set(['levels', 'wireFormat', 'wireValues', 'replay']);
// Mirror the runtime normalizer (custom-provider-config.mjs): the same level
// list (CUSTOM_REASONING_LEVELS, kept identical by custom-provider-validation
// test) and limits no looser than its own.
export const CUSTOM_REASONING_LEVELS = ['none', 'minimal', 'low', 'medium', 'high', 'xhigh', 'max'] as const;
const CUSTOM_WIRE_FORMATS = new Set(['standard', 'deepseek']);
export const CUSTOM_MAX_OVERRIDES = 500;
export const CUSTOM_MAX_HEADERS = 64;
export const CUSTOM_MAX_MODEL_ID = 256;
export const CUSTOM_MAX_NAME = 200;
export const CUSTOM_MAX_WIRE_VALUE = 64;
// Same transport rules as provider-admin.mjs (validateCustomTransportFields).
export const CUSTOM_MAX_API_KEY = 65_536;
export const CUSTOM_PROVIDER_ID = /^custom-[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/;
const CUSTOM_API_KEY_ENV = /^[A-Za-z_][A-Za-z0-9_]{0,127}$/;
const UNSAFE_KEYS = new Set(['__proto__', 'constructor', 'prototype']);
const CUSTOM_LEVEL_ALIASES: Readonly<Record<string, string>> = { ultra: 'max' };

/** Canonical level like the runtime (trimmed, case-folded, `ultra` → `max`), or null. */
function canonicalLevel(value: unknown): string | null {
  if (typeof value !== 'string') return null;
  const text = value.trim().toLowerCase();
  const level = CUSTOM_LEVEL_ALIASES[text] ?? text;
  return (CUSTOM_REASONING_LEVELS as readonly string[]).includes(level) ? level : null;
}

function boundedCustomText(value: unknown, name: string, maximum: number): string {
  const text = requiredString(value, name, maximum);
  if (hasControlCharacter(text)) throw new TypeError(`${name} is invalid.`);
  return text;
}

function plainRecord(value: unknown, name: string): Record<string, unknown> {
  if (!value || typeof value !== 'object' || Array.isArray(value)) throw new TypeError(`${name} is invalid.`);
  return value as Record<string, unknown>;
}

// Additional API keys beside the primary one (provider-accounts.mjs
// MAX_ACCOUNTS keys in all), the same rules as provider-admin.mjs
// (validateExtraApiKeys): `{ id }` keeps a saved key, `{ apiKey }` adds one.
export const CUSTOM_MAX_EXTRA_API_KEYS = 19;
const CUSTOM_KEY_ID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/;

function requiredCustomExtraApiKeys(value: unknown): void {
  if (!Array.isArray(value) || value.length > CUSTOM_MAX_EXTRA_API_KEYS) {
    throw new TypeError('custom provider extraApiKeys are invalid.');
  }
  const ids = new Set<unknown>();
  for (const item of value) {
    const row = plainRecord(item, 'custom provider extraApiKeys');
    requireAllowedKeys(row, new Set(['id', 'apiKey']), 'custom provider extraApiKeys');
    if (row.id !== undefined && (typeof row.id !== 'string' || !CUSTOM_KEY_ID.test(row.id) || ids.has(row.id))) {
      throw new TypeError('custom provider extraApiKeys id is invalid.');
    }
    if (row.apiKey !== undefined && (typeof row.apiKey !== 'string' || row.apiKey.length > CUSTOM_MAX_API_KEY)) {
      throw new TypeError('custom provider extraApiKeys apiKey is invalid.');
    }
    if (row.id === undefined && !(typeof row.apiKey === 'string' && row.apiKey.trim())) {
      throw new TypeError('custom provider additional API key is empty.');
    }
    if (row.id !== undefined) ids.add(row.id);
  }
}

/** Shape check only; semantic validation (URL, model rules) is the runtime's. */
export function requiredCustomProviderInput(value: unknown, modelsOptional = false): Record<string, unknown> {
  const input = plainRecord(value, 'custom provider');
  requireAllowedKeys(input, CUSTOM_PROVIDER_KEYS, 'custom provider');
  if (input.id !== undefined && (typeof input.id !== 'string' || !CUSTOM_PROVIDER_ID.test(input.id))) {
    throw new TypeError('custom provider id is invalid.');
  }
  boundedCustomText(input.name, 'custom provider name', CUSTOM_MAX_NAME);
  if (typeof input.protocol !== 'string' || !CUSTOM_PROTOCOLS.has(input.protocol)) {
    throw new TypeError('custom provider protocol is invalid.');
  }
  requiredString(input.baseURL, 'custom provider baseURL', 2048);
  if (input.apiKey !== undefined && (typeof input.apiKey !== 'string' || input.apiKey.length > CUSTOM_MAX_API_KEY)) {
    throw new TypeError('custom provider apiKey is invalid.');
  }
  if (input.apiKeyEnv !== undefined && input.apiKeyEnv !== null) {
    if (typeof input.apiKeyEnv !== 'string' || !CUSTOM_API_KEY_ENV.test(input.apiKeyEnv)) {
      throw new TypeError('custom provider apiKeyEnv is invalid.');
    }
    if (input.auth === 'none') throw new TypeError('custom provider apiKeyEnv requires key auth.');
    if (typeof input.apiKey === 'string' && input.apiKey !== '') {
      throw new TypeError('custom provider apiKey and apiKeyEnv are mutually exclusive.');
    }
  }
  if (input.extraApiKeys !== undefined) requiredCustomExtraApiKeys(input.extraApiKeys);
  if (input.schemaVersion !== undefined && input.schemaVersion !== 2) {
    throw new TypeError('custom provider schemaVersion is invalid.');
  }
  if (input.enabled !== undefined && typeof input.enabled !== 'boolean') {
    throw new TypeError('custom provider enabled is invalid.');
  }
  if (input.auth !== undefined && input.auth !== 'key' && input.auth !== 'none') {
    throw new TypeError('custom provider auth is invalid.');
  }
  if (input.type !== undefined && input.type !== 'custom') {
    throw new TypeError('custom provider type is invalid.');
  }
  if (
    (input.media !== undefined ||
      input.discovery !== undefined ||
      input.modelOverrides !== undefined ||
      input.wires !== undefined ||
      input.modelWires !== undefined ||
      input.headers !== undefined ||
      input.requestBody !== undefined) &&
    input.schemaVersion !== 2
  ) {
    throw new TypeError('custom provider schemaVersion is invalid.');
  }
  if (input.media !== undefined && input.media !== null) {
    const media = plainRecord(input.media, 'custom provider media');
    requireAllowedKeys(media, CUSTOM_MEDIA_KEYS, 'custom provider media');
    for (const key of CUSTOM_MEDIA_KEYS) {
      if (media[key] !== undefined && media[key] !== null) {
        boundedCustomText(media[key], `custom provider media ${key}`, 2048);
      }
    }
  }
  if (input.requestBody !== undefined) plainRecord(input.requestBody, 'custom provider requestBody');
  if (input.headers !== undefined) requiredCustomHeaders(input.headers);
  if (input.wires !== undefined) requiredCustomWires(input.wires);
  if (input.modelWires !== undefined) requiredCustomModelWires(input.modelWires);
  if (input.schemaVersion === 2 && input.models !== undefined) {
    throw new TypeError('custom provider models are invalid.');
  }
  if (input.discovery !== undefined) {
    const discovery = plainRecord(input.discovery, 'custom provider discovery');
    requireAllowedKeys(discovery, CUSTOM_DISCOVERY_KEYS, 'custom provider discovery');
    if (discovery.newModelsHidden !== undefined && typeof discovery.newModelsHidden !== 'boolean') {
      throw new TypeError('custom provider discovery is invalid.');
    }
  }
  if (input.modelOverrides !== undefined) {
    const overrides = plainRecord(input.modelOverrides, 'custom provider modelOverrides');
    const ids = Object.keys(overrides);
    if (ids.length > CUSTOM_MAX_OVERRIDES) throw new TypeError('custom provider modelOverrides are too large.');
    for (const modelId of ids) {
      requireSafeModelId(modelId);
      validateCustomModelOverride(overrides[modelId], false, input.protocol);
    }
  }
  if (input.models === undefined && (modelsOptional || input.schemaVersion === 2)) {
    return input;
  }
  requiredCustomLegacyModels(input.models);
  return input;
}

function requiredCustomHeaders(value: unknown): void {
  const headers = plainRecord(value, 'custom provider headers');
  const values = Object.values(headers);
  if (values.length > CUSTOM_MAX_HEADERS) throw new TypeError('custom provider headers are too large.');
  if (values.some((header) => typeof header !== 'string')) {
    throw new TypeError('custom provider headers are invalid.');
  }
}

function requiredCustomWires(wires: unknown): void {
  if (
    !Array.isArray(wires) ||
    wires.length === 0 ||
    wires.length > CUSTOM_WIRES.size ||
    wires.some((wire) => typeof wire !== 'string' || !CUSTOM_WIRES.has(wire))
  ) {
    throw new TypeError('custom provider wires are invalid.');
  }
}

function requiredCustomModelWires(value: unknown): void {
  const modelWires = plainRecord(value, 'custom provider modelWires');
  const ids = Object.keys(modelWires);
  if (ids.length > CUSTOM_MAX_OVERRIDES) throw new TypeError('custom provider modelWires are too large.');
  for (const modelId of ids) {
    requireSafeModelId(modelId);
    const wire = modelWires[modelId];
    if (typeof wire !== 'string' || !CUSTOM_WIRES.has(wire)) {
      throw new TypeError('custom provider modelWires are invalid.');
    }
  }
}

function requiredCustomLegacyModels(models: unknown): void {
  if (!Array.isArray(models) || models.length > CUSTOM_MAX_OVERRIDES)
    throw new TypeError('custom provider models are invalid.');
  for (const model of models) {
    const row = plainRecord(model, 'custom provider model');
    requireAllowedKeys(row, CUSTOM_MODEL_KEYS, 'custom provider model');
    requiredString(row.id, 'custom provider model id', CUSTOM_MAX_MODEL_ID);
    if (row.name !== undefined) requiredString(row.name, 'custom provider model name', CUSTOM_MAX_NAME);
    for (const key of ['contextWindow', 'maxOutputTokens']) {
      if (row[key] !== undefined && (!Number.isSafeInteger(row[key]) || Number(row[key]) <= 0)) {
        throw new TypeError(`custom provider model ${key} is invalid.`);
      }
    }
  }
}

function requireSafeModelId(modelId: string): void {
  if (
    !modelId.trim() ||
    modelId !== modelId.trim() ||
    modelId.length > CUSTOM_MAX_MODEL_ID ||
    hasControlCharacter(modelId) ||
    UNSAFE_KEYS.has(modelId)
  ) {
    throw new TypeError('custom provider model id is invalid.');
  }
}

function validateCustomModelOverride(value: unknown, patch: boolean, protocol?: unknown): void {
  const row = plainRecord(value, 'custom provider model override');
  requireAllowedKeys(row, CUSTOM_OVERRIDE_KEYS, 'custom provider model override');
  const nullable = (v: unknown) => patch && v === null;
  for (const key of ['manual', 'hidden', 'supportsVision', 'supportsImageGeneration']) {
    if (row[key] !== undefined && !nullable(row[key]) && typeof row[key] !== 'boolean') {
      throw new TypeError(`custom provider model ${key} is invalid.`);
    }
  }
  if (row.name !== undefined && !nullable(row.name))
    boundedCustomText(row.name, 'custom provider model name', CUSTOM_MAX_NAME);
  for (const key of ['contextWindow', 'maxOutputTokens']) {
    const v = row[key];
    if (v !== undefined && !nullable(v) && (!Number.isSafeInteger(v) || Number(v) <= 0)) {
      throw new TypeError(`custom provider model ${key} is invalid.`);
    }
  }
  // Shape only; the runtime normalizer refuses the app-owned keys and headers.
  if (row.requestBody !== undefined && !nullable(row.requestBody))
    plainRecord(row.requestBody, 'custom provider requestBody');
  if (row.requestHeaders !== undefined && !nullable(row.requestHeaders)) {
    const headers = plainRecord(row.requestHeaders, 'custom provider requestHeaders');
    const values = Object.values(headers);
    if (values.length > CUSTOM_MAX_HEADERS || values.some((value) => typeof value !== 'string')) {
      throw new TypeError('custom provider requestHeaders are invalid.');
    }
  }
  if (row.reasoning === undefined || nullable(row.reasoning)) return;
  validateCustomReasoning(row.reasoning, patch, protocol);
}

function validateCustomReasoning(value: unknown, patch: boolean, protocol: unknown): void {
  const nullable = (v: unknown) => patch && v === null;
  const reasoning = plainRecord(value, 'custom provider reasoning');
  requireAllowedKeys(reasoning, CUSTOM_REASONING_KEYS, 'custom provider reasoning');
  const { levels, wireFormat, wireValues, replay } = reasoning;
  let declared: Set<string> | null = null;
  if (levels !== undefined && !nullable(levels)) {
    if (!Array.isArray(levels) || levels.length > CUSTOM_REASONING_LEVELS.length) {
      throw new TypeError('custom provider reasoning levels are invalid.');
    }
    declared = new Set();
    for (const entry of levels) {
      const level = canonicalLevel(entry);
      if (!level || declared.has(level)) throw new TypeError('custom provider reasoning levels are invalid.');
      declared.add(level);
    }
  }
  if (wireFormat !== undefined && !nullable(wireFormat)) {
    const format = typeof wireFormat === 'string' ? wireFormat.trim() : '';
    if (
      !CUSTOM_WIRE_FORMATS.has(format) ||
      (format === 'deepseek' && protocol !== undefined && protocol !== 'openai-chat')
    ) {
      throw new TypeError('custom provider reasoning wireFormat is invalid.');
    }
  }
  if (replay !== undefined && !nullable(replay) && typeof replay !== 'boolean') {
    throw new TypeError('custom provider reasoning replay is invalid.');
  }
  if (wireValues !== undefined && !nullable(wireValues)) {
    const values = plainRecord(wireValues, 'custom provider reasoning wireValues');
    const seen = new Set<string>();
    for (const [key, wire] of Object.entries(values)) {
      const level = canonicalLevel(key);
      if (
        !level ||
        seen.has(level) ||
        (!patch && declared && !declared.has(level)) ||
        typeof wire !== 'string' ||
        !wire.trim() ||
        wire.trim().length > CUSTOM_MAX_WIRE_VALUE ||
        hasControlCharacter(wire.trim())
      ) {
        throw new TypeError('custom provider reasoning wireValues are invalid.');
      }
      seen.add(level);
    }
  }
}

/** Shape check for updateCustomProviderModel(id, modelId, patch); patch null deletes the override. */
export function requiredCustomModelPatch(id: unknown, modelId: unknown, patch: unknown): void {
  requiredString(id, 'custom provider id', 128);
  requireSafeModelId(requiredString(modelId, 'custom provider model id', CUSTOM_MAX_MODEL_ID));
  if (patch !== null) validateCustomModelOverride(patch, true);
}

const MODEL_PREFERENCE_KEYS: ReadonlySet<string> = new Set(['model', 'hidden', 'favorite']);
export const MODEL_PREFERENCE_CHANGES_MAX = 5_000;

/** Shape check for setModelPreferences(provider, [{ model, hidden?, favorite? }]). */
export function requiredModelPreferences(provider: unknown, changes: unknown): void {
  requiredString(provider, 'provider id', 128);
  if (!Array.isArray(changes) || changes.length > MODEL_PREFERENCE_CHANGES_MAX) {
    throw new TypeError('model preference changes are invalid.');
  }
  for (const raw of changes) {
    const change = plainRecord(raw, 'model preference change');
    requireAllowedKeys(change, MODEL_PREFERENCE_KEYS, 'model preference change');
    requireSafeModelId(requiredString(change.model, 'model id', CUSTOM_MAX_MODEL_ID));
    for (const key of ['hidden', 'favorite']) {
      if (change[key] !== undefined && typeof change[key] !== 'boolean') {
        throw new TypeError(`model preference ${key} is invalid.`);
      }
    }
  }
}
