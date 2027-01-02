import assert from 'node:assert/strict';
import test from 'node:test';

import type { BlobRef, InitializeResponse, Json, ProgressiveChunkInfo, PutBlobProgress } from '../src/api.ts';
import { BlobChannel, type BlobHost } from '../src/client/blobs.ts';
import { fromB64, toB64 } from '../src/client/values.ts';

function fakeServer(overrides: Partial<InitializeResponse['limits']> = {}): InitializeResponse {
  return {
    serverInstanceId: 'srv-1',
    protocolVersion: '1',
    serverInfo: { name: 'test', version: '0.2.0', features: [] },
    limits: {
      maxBlobPageBytes: 16,
      maxBlobPutChunkBytes: 16,
      maxUploadInFlightBytes: 128,
      maxMediaFrameBytes: 65536,
      maxMessageBytes: 1024 * 1024,
      maxInflightRequests: 32,
      maxQueuedRequests: 64,
      ...overrides,
    },
  } as unknown as InitializeResponse;
}

test('readBlobRange reads an exact byte slice and rejects invalid ranges fail-closed', async () => {
  const payload = new Uint8Array(64);
  for (let i = 0; i < payload.length; i += 1) payload[i] = (i * 7 + 3) & 0xff;
  const requests: Array<{ offset: number; length: number }> = [];

  const host: BlobHost = {
    server: fakeServer({ maxBlobPageBytes: 16 }),
    async run(_method, params) {
      const p = params as { offset: number; length: number };
      requests.push({ offset: p.offset, length: p.length });
      return { bytesB64: toB64(payload.subarray(p.offset, p.offset + p.length)) } as unknown as Json;
    },
    bounded: (_m, _t, _o, start) => start({} as never, new Promise(() => {})),
  };
  const channel = new BlobChannel(host);
  const ref: BlobRef = { blob: { digest: 'sha256:test', bytes: payload.length, mediaType: 'video/mp4' } };

  const slice = await channel.readBlobRange(ref, { offset: 10, length: 25 }, { maxChunkBytes: 10 });
  assert.deepEqual(slice, payload.subarray(10, 35));
  assert.deepEqual(requests, [
    { offset: 10, length: 10 },
    { offset: 20, length: 10 },
    { offset: 30, length: 5 },
  ]);

  // Empty range returns zero bytes without sending RPCs.
  const empty = await channel.readBlobRange(ref, { offset: 10, length: 0 });
  assert.equal(empty.length, 0);
  assert.equal(requests.length, 3);

  // Out-of-bounds or negative offsets fail closed.
  const isViolation = (pattern: RegExp) => (err: { detail?: { kind?: string; what?: string } }) =>
    err?.detail?.kind === 'protocolViolation' && pattern.test(String(err?.detail?.what ?? ''));
  await assert.rejects(
    () => channel.readBlobRange(ref, { offset: -1, length: 5 }),
    isViolation(/invalid blob range offset/)
  );
  await assert.rejects(
    () => channel.readBlobRange(ref, { offset: 65, length: 5 }),
    isViolation(/invalid blob range offset/)
  );
  await assert.rejects(
    () => channel.readBlobRange(ref, { offset: 0, length: -2 }),
    isViolation(/invalid blob range length/)
  );
});

test('windowed progressive read respects bounded in-flight limit and emits chunks strictly in order', async () => {
  const payload = new Uint8Array(80);
  for (let i = 0; i < payload.length; i += 1) payload[i] = i;

  let active = 0;
  let maxObservedActive = 0;
  const resolvers: Array<{ offset: number; resolve: () => void }> = [];

  const host: BlobHost = {
    server: fakeServer({ maxBlobPageBytes: 16 }),
    run(_method, params) {
      const p = params as { offset: number; length: number };
      active += 1;
      maxObservedActive = Math.max(maxObservedActive, active);
      return new Promise<Json>((resolve) => {
        resolvers.push({
          offset: p.offset,
          resolve: () => {
            active -= 1;
            resolve({ bytesB64: toB64(payload.subarray(p.offset, p.offset + p.length)) } as unknown as Json);
          },
        });
      });
    },
    bounded: (_m, _t, _o, start) => start({} as never, new Promise(() => {})),
  };

  const channel = new BlobChannel(host);
  const ref: BlobRef = { blob: { digest: 'sha256:win', bytes: payload.length, mediaType: 'video/mp4' } };

  const firstChunks: Array<{ bytes: Uint8Array; info: ProgressiveChunkInfo }> = [];
  const emittedOffsets: number[] = [];

  const reading = channel.readBlobProgressive(ref, {
    maxInFlightChunks: 2,
    onFirstChunk: (bytes, info) => firstChunks.push({ bytes, info }),
    onChunk: (_bytes, info) => emittedOffsets.push(info.offset),
  });

  // Wait for initial window of 2 chunks to dispatch.
  await new Promise((r) => setImmediate(r));
  assert.equal(maxObservedActive, 2);
  assert.equal(resolvers.length, 2);

  // Resolve chunk 1 (offset 16) BEFORE chunk 0 (offset 0) to verify strict ordering.
  resolvers[1]?.resolve();
  await new Promise((r) => setImmediate(r));
  assert.equal(firstChunks.length, 0, 'chunk 1 must wait for chunk 0 before emitting');
  assert.deepEqual(emittedOffsets, []);

  // Resolve chunk 0 -> both chunk 0 and chunk 1 flush in order immediately.
  resolvers[0]?.resolve();
  await new Promise((r) => setImmediate(r));
  assert.equal(firstChunks.length, 1);
  assert.equal(firstChunks[0]?.info.offset, 0);
  assert.deepEqual(emittedOffsets, [0, 16]);

  // Drain remaining chunks.
  while (resolvers.length < 5) {
    await new Promise((r) => setImmediate(r));
    while (resolvers.length > 2) {
      const next = resolvers.pop();
      next?.resolve();
      await new Promise((r) => setImmediate(r));
    }
    break;
  }
  // Finish all remaining dispatched resolvers in loop until reading resolves.
  const drain = setInterval(() => {
    const item = resolvers.find((r) => r.offset >= 32);
    if (item) {
      resolvers.splice(resolvers.indexOf(item), 1);
      item.resolve();
    }
  }, 1);
  try {
    const full = await reading;
    assert.deepEqual(full, payload);
    assert.deepEqual(emittedOffsets, [0, 16, 32, 48, 64]);
    assert.ok(maxObservedActive <= 2, `bounded window violated: ${maxObservedActive}`);
  } finally {
    clearInterval(drain);
  }
});

test('putBlob enforces caller maxInFlightChunks, maxInFlightBytes, pacing, progress, and abort signal', async () => {
  const payload = new Uint8Array(64);
  for (let i = 0; i < payload.length; i += 1) payload[i] = (i * 3) & 0xff;

  let active = 0;
  let peakActive = 0;
  const received = new Uint8Array(64);
  const host: BlobHost = {
    server: fakeServer({ maxBlobPutChunkBytes: 16, maxUploadInFlightBytes: 1024 }),
    async run(_method, params) {
      const p = params as { offset: number; bytesB64: string };
      active += 1;
      peakActive = Math.max(peakActive, active);
      await new Promise((r) => setTimeout(r, 2));
      const chunk = fromB64(p.bytesB64);
      received.set(chunk, p.offset);
      active -= 1;
      return {} as Json;
    },
    bounded: (_m, _t, _o, start) => start({} as never, new Promise(() => {})),
  };

  const channel = new BlobChannel(host);
  const progressEvents: PutBlobProgress[] = [];
  const ref = await channel.putBlob(payload, 'video/mp4', {
    maxInFlightChunks: 2,
    maxInFlightBytes: 64,
    paceDelayMs: 1,
    onProgress: (p) => progressEvents.push(p),
  });

  assert.equal(ref.blob.bytes, 64);
  assert.deepEqual(received, payload);
  assert.ok(peakActive <= 2, `expected <= 2 concurrent upload chunks, got ${peakActive}`);
  assert.equal(progressEvents.length, 4);
  assert.equal(progressEvents.at(-1)?.done, true);
  assert.equal(progressEvents.at(-1)?.uploadedBytes, 64);

  // Aborted signal fails cleanly before dispatching.
  const aborted = new AbortController();
  aborted.abort();
  await assert.rejects(
    () => channel.putBlob(payload, 'video/mp4', { signal: aborted.signal }),
    (err: { detail?: { kind?: string } }) => err?.detail?.kind === 'requestTimeout'
  );
});
