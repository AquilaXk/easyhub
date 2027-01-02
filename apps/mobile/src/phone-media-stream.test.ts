import assert from 'node:assert/strict';
import test from 'node:test';

import type { BlobRef } from '../../../packages/protocol-client/src/index.ts';
import {
  buildMediaVariantUrl,
  captureVideoElementFirstFrame,
  classifyMediaKind,
  loadFirstFramePreview,
  parseContentRange,
  planMediaStream,
  streamMediaRanges,
  type MediaChunkEvent,
  type MediaRouteConfig,
} from './phone-media-stream.ts';

const ROUTE: MediaRouteConfig = {
  base: 'https://relay.example',
  token: 'tok-123',
  sid: 'A'.repeat(43),
  supported: true,
  enc: 'e2ee1',
};

test('media kind classification, variant URL building, and Content-Range parsing', () => {
  assert.equal(classifyMediaKind('video/mp4; codecs="avc1"'), 'video');
  assert.equal(classifyMediaKind('image/webp'), 'image');
  assert.equal(classifyMediaKind('application/pdf'), 'other');

  const posterUrl = buildMediaVariantUrl(ROUTE, '0123456789abcdef', 'poster');
  assert.equal(
    posterUrl,
    `https://relay.example/media/0123456789abcdef?variant=poster&sid=${'A'.repeat(43)}&enc=e2ee1&token=tok-123`
  );
  assert.equal(buildMediaVariantUrl({ ...ROUTE, supported: false }, '0123456789abcdef', 'poster'), '');

  assert.deepEqual(parseContentRange('bytes 0-1023/4096'), { start: 0, end: 1023, total: 4096 });
  assert.deepEqual(parseContentRange('bytes 1024-2047/*'), { start: 1024, end: 2047, total: null });
  assert.equal(parseContentRange('bytes 2048-1024/4096'), null);
  assert.equal(parseContentRange('invalid'), null);
});

test('planMediaStream generates bounded Range windows for video and image streams', () => {
  const plan = planMediaStream({
    mimeType: 'video/mp4',
    totalBytes: 5000,
    chunkBytes: 2048,
    maxInFlightChunks: 99,
    paceDelayMs: 5,
  });
  assert.equal(plan.kind, 'video');
  assert.equal(plan.chunkBytes, 2048);
  assert.equal(plan.maxInFlightChunks, 4);
  assert.equal(plan.paceDelayMs, 5);
  assert.deepEqual(plan.ranges, [
    { start: 0, end: 2047, rangeHeader: 'bytes=0-2047' },
    { start: 2048, end: 4095, rangeHeader: 'bytes=2048-4095' },
    { start: 4096, end: 4999, rangeHeader: 'bytes=4096-4999' },
  ]);
});

test('streamMediaRanges streams 206 Partial Content chunks in order with immediate onFirstChunk', async () => {
  const full = new Uint8Array(5000);
  for (let i = 0; i < full.length; i += 1) full[i] = (i * 13 + 5) & 0xff;
  const requestedRanges: string[] = [];

  const fetchImpl = async (_url: string, init?: RequestInit): Promise<Response> => {
    const range = (init?.headers as Record<string, string>)?.Range ?? '';
    requestedRanges.push(range);
    const match = /^bytes=(\d+)-(\d+)$/.exec(range);
    assert.ok(match);
    const start = Number(match[1]);
    const end = Math.min(full.length - 1, Number(match[2]));
    const body = full.subarray(start, end + 1);
    return new Response(body, {
      status: 206,
      headers: {
        'Content-Type': 'video/mp4',
        'Content-Range': `bytes ${start}-${end}/${full.length}`,
      },
    });
  };

  const firstEvents: MediaChunkEvent[] = [];
  const allEvents: MediaChunkEvent[] = [];
  const bytes = await streamMediaRanges({
    route: ROUTE,
    assetId: '0123456789abcdef',
    mimeType: 'video/mp4',
    chunkBytes: 2048,
    paceDelayMs: 1,
    fetchImpl,
    onFirstChunk: (ev) => firstEvents.push(ev),
    onChunk: (ev) => allEvents.push(ev),
  });

  assert.deepEqual(bytes, full);
  assert.deepEqual(requestedRanges, ['bytes=0-2047', 'bytes=2048-4095', 'bytes=4096-4999']);
  assert.equal(firstEvents.length, 1);
  assert.equal(firstEvents[0].offset, 0);
  assert.equal(firstEvents[0].totalBytes, 5000);
  assert.equal(firstEvents[0].done, false);
  assert.equal(allEvents.length, 3);
  assert.equal(allEvents[2].done, true);
});

test('streamMediaRanges falls back seamlessly to protocol-client progressive blob read on 503', async () => {
  const expected = new Uint8Array([1, 2, 3, 4, 5, 6]);
  const blobRef: BlobRef = { blob: { digest: 'sha256:fallback', bytes: expected.length, mediaType: 'image/png' } };
  let firstCalled = false;

  const bytes = await streamMediaRanges({
    route: ROUTE,
    assetId: '0123456789abcdef',
    mimeType: 'image/png',
    fetchImpl: async () => new Response('unsupported', { status: 503 }),
    blobRef,
    blobClient: {
      readBlobProgressive: async (_ref, opts) => {
        opts?.onFirstChunk?.(expected, { offset: 0, totalBytes: expected.length, done: true });
        opts?.onChunk?.(expected, { offset: 0, totalBytes: expected.length, done: true });
        return expected;
      },
      readBlobRange: async () => expected,
    },
    onFirstChunk: () => {
      firstCalled = true;
    },
  });

  assert.deepEqual(bytes, expected);
  assert.equal(firstCalled, true);
});

test('loadFirstFramePreview prefers poster for video, falls back to thumb, range-head, and blob-head', async () => {
  const posterBytes = new Uint8Array([0xff, 0xd8, 0xff, 0xd9]);
  const seenUrls: string[] = [];

  // 1. Video poster succeeds immediately.
  const poster = await loadFirstFramePreview({
    route: ROUTE,
    assetId: '0123456789abcdef',
    mimeType: 'video/mp4',
    fetchImpl: async (url) => {
      seenUrls.push(url);
      return new Response(posterBytes, { status: 200, headers: { 'Content-Type': 'image/jpeg' } });
    },
  });
  assert.equal(poster.source, 'poster');
  assert.equal(poster.complete, true);
  assert.deepEqual(poster.bytes, posterBytes);
  assert.match(seenUrls[0], /variant=poster/);

  // 2. Video poster 404 + thumb 404 -> falls back to initial Range head slice.
  const headSlice = new Uint8Array(128).fill(9);
  const rangeHead = await loadFirstFramePreview({
    route: ROUTE,
    assetId: '0123456789abcdef',
    mimeType: 'video/mp4',
    previewBytes: 2048,
    fetchImpl: async (url, init) => {
      if (url.includes('variant=poster') || url.includes('variant=thumb')) {
        return new Response('missing', { status: 404 });
      }
      assert.equal((init?.headers as Record<string, string>)?.Range, 'bytes=0-2047');
      return new Response(headSlice, {
        status: 206,
        headers: { 'Content-Type': 'video/mp4', 'Content-Range': 'bytes 0-127/10000' },
      });
    },
  });
  assert.equal(rangeHead.source, 'range-head');
  assert.equal(rangeHead.complete, false);
  assert.deepEqual(rangeHead.bytes, headSlice);

  // 3. Unsupported HTTP media lane -> falls back to blob range head.
  const blobHeadBytes = new Uint8Array([42, 43, 44]);
  const blobRef: BlobRef = { blob: { digest: 'sha256:vid', bytes: 10_000, mediaType: 'video/mp4' } };
  const blobPreview = await loadFirstFramePreview({
    route: { ...ROUTE, supported: false },
    assetId: '0123456789abcdef',
    mimeType: 'video/mp4',
    blobRef,
    blobClient: {
      readBlobProgressive: async () => blobHeadBytes,
      readBlobRange: async (_ref, range) => {
        assert.equal(range.offset, 0);
        return blobHeadBytes;
      },
    },
  });
  assert.equal(blobPreview.source, 'blob-head');
  assert.equal(blobPreview.complete, false);
  assert.deepEqual(blobPreview.bytes, blobHeadBytes);
});

test('streamMediaRanges fails closed on missing, repeating, overlapping, mismatched, or unbounded 206 Content-Range responses', async () => {
  // 1. Missing Content-Range header on 206 must fail closed.
  await assert.rejects(
    () =>
      streamMediaRanges({
        route: ROUTE,
        assetId: '0123456789abcdef',
        mimeType: 'video/mp4',
        chunkBytes: 1024,
        paceDelayMs: 0,
        fetchImpl: async () => new Response(new Uint8Array(100), { status: 206 }),
      }),
    /missing or invalid Content-Range/
  );

  // 2. Repeating/non-advancing Content-Range (0-99/1000000 twice) must fail closed on 2nd chunk instead of looping/OOM.
  let repeatCalls = 0;
  await assert.rejects(
    () =>
      streamMediaRanges({
        route: ROUTE,
        assetId: '0123456789abcdef',
        mimeType: 'video/mp4',
        chunkBytes: 1024,
        paceDelayMs: 0,
        fetchImpl: async () => {
          repeatCalls += 1;
          return new Response(new Uint8Array(100), {
            status: 206,
            headers: { 'Content-Range': 'bytes 0-99/1000000' },
          });
        },
      }),
    /does not match expected offset/
  );
  assert.equal(repeatCalls, 2);

  // 3. Body length mismatching Content-Range span must fail closed.
  await assert.rejects(
    () =>
      streamMediaRanges({
        route: ROUTE,
        assetId: '0123456789abcdef',
        mimeType: 'video/mp4',
        chunkBytes: 1024,
        paceDelayMs: 0,
        fetchImpl: async () =>
          new Response(new Uint8Array(50), {
            status: 206,
            headers: { 'Content-Range': 'bytes 0-99/1000' },
          }),
      }),
    /does not match Content-Range span/
  );

  // 4. Chunk exceeding requested chunkBytes must fail closed.
  await assert.rejects(
    () =>
      streamMediaRanges({
        route: ROUTE,
        assetId: '0123456789abcdef',
        mimeType: 'video/mp4',
        chunkBytes: 1024,
        paceDelayMs: 0,
        fetchImpl: async () =>
          new Response(new Uint8Array(2048), {
            status: 206,
            headers: { 'Content-Range': 'bytes 0-2047/4096' },
          }),
      }),
    /out of bounds/
  );

  // 5. Mid-stream totalBytes mutation must fail closed.
  let step = 0;
  await assert.rejects(
    () =>
      streamMediaRanges({
        route: ROUTE,
        assetId: '0123456789abcdef',
        mimeType: 'video/mp4',
        chunkBytes: 1024,
        paceDelayMs: 0,
        fetchImpl: async () => {
          step += 1;
          if (step === 1) {
            return new Response(new Uint8Array(1024), {
              status: 206,
              headers: { 'Content-Range': 'bytes 0-1023/4096' },
            });
          }
          return new Response(new Uint8Array(1024), {
            status: 206,
            headers: { 'Content-Range': 'bytes 1024-2047/9999' },
          });
        },
      }),
    /total changed mid-stream/
  );

  // 6. Exceeding maxIterations cap must fail closed.
  await assert.rejects(
    () =>
      streamMediaRanges({
        route: ROUTE,
        assetId: '0123456789abcdef',
        mimeType: 'video/mp4',
        chunkBytes: 1024,
        paceDelayMs: 0,
        maxIterations: 2,
        fetchImpl: async (_url, init) => {
          const match = /^bytes=(\d+)-/.exec((init?.headers as Record<string, string>)?.Range ?? '');
          const start = Number(match?.[1] ?? 0);
          return new Response(new Uint8Array(1024), {
            status: 206,
            headers: { 'Content-Range': `bytes ${start}-${start + 1023}/100000` },
          });
        },
      }),
    /exceeded maximum chunk iterations/
  );
});

test('captureVideoElementFirstFrame extracts JPEG poster data URL and handles missing DOM safely', () => {
  assert.equal(captureVideoElementFirstFrame({ videoWidth: 0, videoHeight: 0 }), null);
  let drawn: unknown[] = [];
  const dataUrl = captureVideoElementFirstFrame({ videoWidth: 640, videoHeight: 360 }, () => ({
    width: 0,
    height: 0,
    getContext() {
      return {
        drawImage(...args: unknown[]) {
          drawn = args;
        },
      };
    },
    toDataURL(type?: string) {
      return `data:${type};base64,ZmFrZQ==`;
    },
  }));
  assert.equal(dataUrl, 'data:image/jpeg;base64,ZmFrZQ==');
  assert.equal(drawn[3], 640);
  assert.equal(drawn[4], 360);
});
