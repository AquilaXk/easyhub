import assert from 'node:assert/strict';
import test from 'node:test';
import { JSDOM } from 'jsdom';

import {
  clearColdStartCacheForHost,
  COLD_START_MUTATION_BLOCKED_CODE,
  ColdStartCacheError,
  coldStartStorageKey,
  createColdStartCache,
  createLiveMutationGate,
  type ColdStartSnapshot,
  type StorageLike,
} from './cold-start-cache.ts';
import { emptyHostBook, forgetHost, parsePairingLink, rememberHost } from './hosts.ts';
import { renderPairing, stateForPreview, STRINGS, viewFor } from './pairing-ui.ts';

function memoryStorage(): StorageLike & { readonly map: Map<string, string> } {
  const map = new Map<string, string>();
  return {
    map,
    getItem: (key) => map.get(key) ?? null,
    setItem: (key, value) => void map.set(key, value),
    removeItem: (key) => void map.delete(key),
  };
}

const DEVICE_A = '0a1b2c3d-4e5f-6071-8293-a4b5c6d7e8f9';
const DEVICE_B = 'f9e8d7c6-b5a4-9382-7160-5f4e3d2c1b0a';

const SAMPLE_SNAPSHOT: ColdStartSnapshot = {
  deviceId: DEVICE_A,
  savedAt: 1_700_000_000_000,
  lastSessionId: 'sess-1',
  sessions: [
    { id: 'sess-1', title: 'Fix relay reconnects', updatedAt: 1_700_000_000_000, status: 'idle' },
    { id: 'sess-2', title: 'Review mobile UX', updatedAt: 1_699_999_900_000, status: 'idle' },
  ],
  lastConversation: {
    sessionId: 'sess-1',
    title: 'Fix relay reconnects',
    messages: [
      { id: 'm1', role: 'user', text: 'Show status' },
      { id: 'm2', role: 'assistant', text: 'All checks passed.' },
    ],
  },
};

test('cold-start cache encrypts last conversation and session list bound to relay key and rejects wrong key or tampering', async () => {
  const storage = memoryStorage();
  const relayKey = 'relay-secret-key-material-0123456789abcdef';
  const cache = createColdStartCache({ deviceId: DEVICE_A, relayKey, storage });

  await cache.save(SAMPLE_SNAPSHOT);
  const storedRaw = storage.getItem(coldStartStorageKey(DEVICE_A));
  assert.ok(storedRaw, 'ciphertext stored under device key');
  // Plaintext conversation content must never appear unencrypted in storage.
  assert.equal(storedRaw.includes('Fix relay reconnects'), false);
  assert.equal(storedRaw.includes('All checks passed'), false);

  const loaded = await cache.load();
  assert.deepEqual(loaded, SAMPLE_SNAPSHOT);

  // Wrong relay key fails closed (returns null).
  const wrongKeyCache = createColdStartCache({
    deviceId: DEVICE_A,
    relayKey: 'different-relay-key-material-fedcba9876543210',
    storage,
  });
  assert.equal(await wrongKeyCache.load(), null);

  // Tampered ciphertext fails closed (returns null).
  const envelope = JSON.parse(storedRaw) as { v: number; iv: string; ct: string };
  envelope.ct = `${envelope.ct.slice(0, -4)}AAAA`;
  storage.setItem(coldStartStorageKey(DEVICE_A), JSON.stringify(envelope));
  assert.equal(await cache.load(), null);
});

test('cold-start cache enforces payload size limit fail-closed', async () => {
  const storage = memoryStorage();
  const cache = createColdStartCache({
    deviceId: DEVICE_A,
    relayKey: 'relay-secret-key-material-0123456789abcdef',
    storage,
    maxBytes: 128,
  });
  await assert.rejects(
    cache.save(SAMPLE_SNAPSHOT),
    (err: unknown) => err instanceof ColdStartCacheError && err.code === 'COLD_START_OVERSIZE'
  );
  assert.equal(storage.getItem(coldStartStorageKey(DEVICE_A)), null);
});

test('live mutation gate blocks mutating actions while reconnecting with cold-start cache until live', async () => {
  const gate = createLiveMutationGate(false);
  assert.equal(gate.isLive(), false);
  assert.equal(gate.isMutationBlocked(), true);

  let executed = false;
  await assert.rejects(
    gate.runMutation('turn/start', async () => {
      executed = true;
      return 'sent';
    }),
    (err: unknown) => err instanceof ColdStartCacheError && err.code === COLD_START_MUTATION_BLOCKED_CODE
  );
  assert.equal(executed, false);

  // Once live connection is established, mutating actions proceed.
  gate.markLive();
  assert.equal(gate.isMutationBlocked(), false);
  const result = await gate.runMutation('turn/start', async () => {
    executed = true;
    return 'sent';
  });
  assert.equal(executed, true);
  assert.equal(result, 'sent');

  // Re-disconnecting blocks mutations again (also works when runMutation is destructured).
  gate.markDisconnected();
  const { runMutation } = gate;
  await assert.rejects(
    runMutation('thread/approval/answer', async () => 'never'),
    (err: unknown) => err instanceof ColdStartCacheError && err.code === COLD_START_MUTATION_BLOCKED_CODE
  );
  assert.throws(
    () => gate.assertLiveForMutation('thread/approval/answer'),
    (err: unknown) => err instanceof ColdStartCacheError && err.code === COLD_START_MUTATION_BLOCKED_CODE
  );
});

test('forget saved PC removes host from picker, clears encrypted cold-start cache, and preserves other hosts', async () => {
  const storage = memoryStorage();
  const cacheA = createColdStartCache({ deviceId: DEVICE_A, relayKey: 'key-a-1234567890', storage });
  const cacheB = createColdStartCache({ deviceId: DEVICE_B, relayKey: 'key-b-1234567890', storage });
  await cacheA.save(SAMPLE_SNAPSHOT);
  await cacheB.save({ ...SAMPLE_SNAPSHOT, deviceId: DEVICE_B });

  const linkA = parsePairingLink(`https://relay.example/d/${DEVICE_A}/`);
  const linkB = parsePairingLink(`https://relay.example/d/${DEVICE_B}/`);
  assert.ok(linkA && linkB);
  let book = rememberHost(rememberHost(emptyHostBook(), linkA, 1, 'Home PC'), linkB, 2, 'Office PC');

  // Render picker with forget hook and click Remove on Home PC.
  const dom = new JSDOM('<!doctype html><div id="screen"></div>');
  const root = dom.window.document.getElementById('screen') as HTMLElement;
  const forgotten: string[] = [];
  const state = stateForPreview('start-with-pcs', STRINGS.en);
  renderPairing(
    root,
    { view: viewFor(state, STRINGS.en), state, strings: STRINGS.en, codeValue: '' },
    {
      onAction() {},
      onCodeInput() {},
      onOpenHost() {},
      onForgetHost(url) {
        forgotten.push(url);
      },
    }
  );
  const forgetButtons = [...root.querySelectorAll<HTMLButtonElement>('button[data-action="forget-pc"]')];
  assert.equal(forgetButtons.length, 2);
  forgetButtons[0]?.click();
  assert.deepEqual(forgotten, [state.pcs?.[0]?.url]);

  // Forgetting DEVICE_A clears its host entry and cold-start cache without touching DEVICE_B.
  book = forgetHost(book, linkA.url);
  clearColdStartCacheForHost(DEVICE_A, storage);
  assert.deepEqual(
    book.hosts.map((h) => h.deviceId),
    [DEVICE_B]
  );
  assert.equal(await cacheA.load(), null);
  assert.equal((await cacheB.load())?.deviceId, DEVICE_B);
});
