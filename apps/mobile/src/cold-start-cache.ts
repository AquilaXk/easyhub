// Encrypted local cold-start cache for mobile: renders the last conversation and
// session list immediately on launch while reconnecting, cryptographically bound to
// the host's relay pairing key, and blocks mutating actions until live.

export const COLD_START_CACHE_PREFIX = 'easyhub.coldstart.';
export const COLD_START_CACHE_VERSION = 1;
export const COLD_START_MAX_BYTES = 2 * 1024 * 1024;
export const COLD_START_MUTATION_BLOCKED_CODE = 'COLD_START_OFFLINE_MUTATION_BLOCKED';

export interface CachedSessionSummary {
  readonly id: string;
  readonly title: string;
  readonly updatedAt: number;
  readonly status?: string;
}

export interface CachedConversationMessage {
  readonly id: string;
  readonly role: 'user' | 'assistant' | 'system';
  readonly text: string;
  readonly timestamp?: number;
}

export interface CachedConversation {
  readonly sessionId: string;
  readonly title: string;
  readonly messages: readonly CachedConversationMessage[];
}

export interface ColdStartSnapshot {
  readonly deviceId: string;
  readonly savedAt: number;
  readonly lastSessionId: string | null;
  readonly sessions: readonly CachedSessionSummary[];
  readonly lastConversation: CachedConversation | null;
}

export interface StorageLike {
  getItem(key: string): string | null;
  setItem(key: string, value: string): void;
  removeItem(key: string): void;
}

export class ColdStartCacheError extends Error {
  readonly code: string;

  constructor(message: string, code: string) {
    super(message);
    this.name = 'ColdStartCacheError';
    this.code = code;
  }
}

const encoder = new TextEncoder();
const decoder = new TextDecoder();

function toBase64(bytes: Uint8Array): string {
  if (typeof Buffer !== 'undefined') return Buffer.from(bytes).toString('base64');
  let binary = '';
  for (const byte of bytes) binary += String.fromCharCode(byte);
  return btoa(binary);
}

function fromBase64(text: string): Uint8Array<ArrayBuffer> {
  if (typeof Buffer !== 'undefined') {
    const buf = Buffer.from(text, 'base64');
    const out = new Uint8Array(new ArrayBuffer(buf.byteLength));
    out.set(buf);
    return out;
  }
  const binary = atob(text);
  const out = new Uint8Array(new ArrayBuffer(binary.length));
  for (let i = 0; i < binary.length; i++) out[i] = binary.charCodeAt(i);
  return out;
}

function keyBytesOf(relayKey: string | Uint8Array): Uint8Array<ArrayBuffer> {
  const raw = typeof relayKey === 'string' ? encoder.encode(relayKey) : relayKey;
  const copy = new Uint8Array(new ArrayBuffer(raw.byteLength));
  copy.set(raw);
  return copy;
}

async function deriveCacheKey(deviceId: string, relayKey: string | Uint8Array): Promise<CryptoKey> {
  const raw = keyBytesOf(relayKey);
  if (raw.byteLength === 0) {
    throw new ColdStartCacheError('Relay key is required for cold-start cache.', 'COLD_START_MISSING_KEY');
  }
  const baseKey = await crypto.subtle.importKey('raw', raw, 'HKDF', false, ['deriveKey']);
  return crypto.subtle.deriveKey(
    {
      name: 'HKDF',
      hash: 'SHA-256',
      salt: encoder.encode(`easyhub-coldstart-salt:${deviceId}`),
      info: encoder.encode('easyhub-coldstart-cache-v1'),
    },
    baseKey,
    { name: 'AES-GCM', length: 256 },
    false,
    ['encrypt', 'decrypt']
  );
}

export function coldStartStorageKey(deviceId: string): string {
  return `${COLD_START_CACHE_PREFIX}${deviceId}`;
}

/** Remove encrypted cold-start cache and per-host cached artifacts when forgetting a PC. */
export function clearColdStartCacheForHost(deviceId: string, storage?: StorageLike | null): void {
  const target = storage ?? (typeof localStorage !== 'undefined' ? localStorage : null);
  if (!target || !deviceId) return;
  try {
    target.removeItem(coldStartStorageKey(deviceId));
  } catch {
    /* storage unavailable */
  }
}

export interface ColdStartCache {
  save(snapshot: ColdStartSnapshot): Promise<void>;
  load(): Promise<ColdStartSnapshot | null>;
  clear(): void;
}

/** Creates an AES-256-GCM cold-start cache cryptographically bound to `(deviceId, relayKey)`. */
export function createColdStartCache(options: {
  readonly deviceId: string;
  readonly relayKey: string | Uint8Array;
  readonly storage?: StorageLike;
  readonly maxBytes?: number;
}): ColdStartCache {
  const { deviceId, relayKey, maxBytes = COLD_START_MAX_BYTES } = options;
  const storage = options.storage ?? (typeof localStorage !== 'undefined' ? localStorage : undefined);
  const storageKey = coldStartStorageKey(deviceId);
  const aad = encoder.encode(`easyhub-coldstart-v1:${deviceId}`);
  let cachedKey: Promise<CryptoKey> | undefined;
  const getKey = (): Promise<CryptoKey> => {
    cachedKey ??= deriveCacheKey(deviceId, relayKey);
    return cachedKey;
  };

  return {
    async save(snapshot: ColdStartSnapshot): Promise<void> {
      if (!storage) return;
      if (snapshot.deviceId !== deviceId) {
        throw new ColdStartCacheError('Snapshot deviceId does not match cache owner.', 'COLD_START_DEVICE_MISMATCH');
      }
      const plaintext = encoder.encode(JSON.stringify(snapshot));
      if (plaintext.byteLength > maxBytes) {
        throw new ColdStartCacheError('Cold-start cache payload exceeds limit.', 'COLD_START_OVERSIZE');
      }
      const iv = new Uint8Array(new ArrayBuffer(12));
      crypto.getRandomValues(iv);
      const key = await getKey();
      const ciphertext = new Uint8Array(
        await crypto.subtle.encrypt({ name: 'AES-GCM', iv, additionalData: aad }, key, plaintext)
      );
      const envelope = JSON.stringify({
        v: COLD_START_CACHE_VERSION,
        iv: toBase64(iv),
        ct: toBase64(ciphertext),
      });
      storage.setItem(storageKey, envelope);
    },

    async load(): Promise<ColdStartSnapshot | null> {
      if (!storage) return null;
      const raw = storage.getItem(storageKey);
      if (!raw || raw.length > maxBytes * 2) return null;
      let parsed: { v?: unknown; iv?: unknown; ct?: unknown };
      try {
        parsed = JSON.parse(raw) as typeof parsed;
      } catch {
        return null;
      }
      if (parsed.v !== COLD_START_CACHE_VERSION || typeof parsed.iv !== 'string' || typeof parsed.ct !== 'string') {
        return null;
      }
      try {
        const iv = fromBase64(parsed.iv);
        const ct = fromBase64(parsed.ct);
        if (iv.byteLength !== 12 || ct.byteLength === 0 || ct.byteLength > maxBytes + 64) return null;
        const key = await getKey();
        const plain = await crypto.subtle.decrypt({ name: 'AES-GCM', iv, additionalData: aad }, key, ct);
        const snapshot = JSON.parse(decoder.decode(plain)) as ColdStartSnapshot;
        if (!snapshot || snapshot.deviceId !== deviceId || !Array.isArray(snapshot.sessions)) return null;
        return snapshot;
      } catch {
        // Wrong relay key, tampered ciphertext, or rotated pairing: fail closed.
        return null;
      }
    },

    clear(): void {
      clearColdStartCacheForHost(deviceId, storage);
    },
  };
}

export interface LiveMutationGate {
  readonly isLive: () => boolean;
  readonly isMutationBlocked: () => boolean;
  markLive(): void;
  markDisconnected(): void;
  assertLiveForMutation(actionName: string): void;
  runMutation<T>(actionName: string, action: () => Promise<T>): Promise<T>;
}

/** Blocks mutating actions while showing cached cold-start state until a live connection is established. */
export function createLiveMutationGate(initialLive = false): LiveMutationGate {
  let live = initialLive;
  const assertLiveForMutation = (actionName: string): void => {
    if (!live) {
      throw new ColdStartCacheError(
        `Cannot run mutating action "${actionName}" while reconnecting with cached state.`,
        COLD_START_MUTATION_BLOCKED_CODE
      );
    }
  };
  return {
    isLive: () => live,
    isMutationBlocked: () => !live,
    markLive() {
      live = true;
    },
    markDisconnected() {
      live = false;
    },
    assertLiveForMutation,
    async runMutation<T>(actionName: string, action: () => Promise<T>): Promise<T> {
      assertLiveForMutation(actionName);
      return action();
    },
  };
}
