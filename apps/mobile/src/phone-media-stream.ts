// Paced chunked HTTP Range video/image streaming & first-frame preview helpers for the mobile client.
// Clean-room implementation that preserves the existing phone RPC & encrypted media lane protocol.
import type { BlobRef, ProgressiveReadOptions } from '../../../packages/protocol-client/src/index.ts';

export type MediaKind = 'video' | 'image' | 'other';
export type MediaVariant = 'original' | 'display' | 'thumb' | 'poster' | 'download';

export const DEFAULT_VIDEO_CHUNK_BYTES = 256 * 1024;
export const DEFAULT_IMAGE_CHUNK_BYTES = 128 * 1024;
export const DEFAULT_PREVIEW_RANGE_BYTES = 64 * 1024;
export const MAX_MOBILE_INFLIGHT_CHUNKS = 4;

export interface MediaRouteConfig {
  readonly base: string;
  readonly token: string | null;
  readonly sid: string | null;
  readonly supported: boolean;
  /** Optional encryption scheme marker (e.g. 'e2ee1'); omitted for plain dev/local lanes. */
  readonly enc?: string;
}

export interface MediaStreamRange {
  readonly start: number;
  readonly end: number;
  readonly rangeHeader: string;
}

export interface MediaStreamPlan {
  readonly kind: MediaKind;
  readonly chunkBytes: number;
  readonly maxInFlightChunks: number;
  readonly paceDelayMs: number;
  readonly ranges: readonly MediaStreamRange[];
}

export interface MediaChunkEvent {
  readonly offset: number;
  readonly totalBytes: number | null;
  readonly bytes: Uint8Array;
  readonly done: boolean;
}

export interface MediaBlobFallbackClient {
  readBlobProgressive(ref: BlobRef, options?: ProgressiveReadOptions): Promise<Uint8Array>;
  readBlobRange(
    ref: BlobRef,
    range: { readonly offset: number; readonly length?: number },
    options?: ProgressiveReadOptions
  ): Promise<Uint8Array>;
}

export interface FirstFramePreviewResult {
  readonly bytes: Uint8Array;
  readonly mimeType: string;
  readonly source: 'poster' | 'thumb' | 'range-head' | 'blob-head';
  readonly complete: boolean;
}

export type FetchLike = (input: string, init?: RequestInit) => Promise<Response>;

export function classifyMediaKind(mimeType: string): MediaKind {
  const normalized = String(mimeType || '')
    .split(';')[0]
    .trim()
    .toLowerCase();
  if (normalized.startsWith('video/')) return 'video';
  if (normalized.startsWith('image/')) return 'image';
  return 'other';
}

export function buildMediaVariantUrl(route: MediaRouteConfig, assetId: string, variant: MediaVariant): string {
  if (!route.supported || !assetId) return '';
  if (!route.sid) return '';
  const base = route.base.replace(/\/+$/, '');
  const query = [`variant=${encodeURIComponent(variant)}`, `sid=${encodeURIComponent(route.sid)}`];
  if (route.enc) query.push(`enc=${encodeURIComponent(route.enc)}`);
  if (route.token) query.push(`token=${encodeURIComponent(route.token)}`);
  return `${base}/media/${encodeURIComponent(assetId)}?${query.join('&')}`;
}

export function parseContentRange(header: string | null | undefined): {
  start: number;
  end: number;
  total: number | null;
} | null {
  const raw = String(header || '').trim();
  const match = /^bytes\s+(\d+)-(\d+)\/(\d+|\*)$/i.exec(raw);
  if (!match) return null;
  const start = Number(match[1]);
  const end = Number(match[2]);
  const total = match[3] === '*' ? null : Number(match[3]);
  if (!Number.isSafeInteger(start) || !Number.isSafeInteger(end) || end < start) return null;
  if (total !== null && (!Number.isSafeInteger(total) || total <= 0 || end >= total)) return null;
  return { start, end, total };
}

export function planMediaStream(input: {
  mimeType: string;
  totalBytes?: number;
  chunkBytes?: number;
  maxInFlightChunks?: number;
  paceDelayMs?: number;
}): MediaStreamPlan {
  const kind = classifyMediaKind(input.mimeType);
  const defaultChunk = kind === 'video' ? DEFAULT_VIDEO_CHUNK_BYTES : DEFAULT_IMAGE_CHUNK_BYTES;
  const chunkBytes =
    input.chunkBytes && Number.isFinite(input.chunkBytes) && input.chunkBytes > 0
      ? Math.max(1024, Math.floor(input.chunkBytes))
      : defaultChunk;
  const maxInFlightChunks = Math.min(MAX_MOBILE_INFLIGHT_CHUNKS, Math.max(1, Math.floor(input.maxInFlightChunks ?? 2)));
  const paceDelayMs = Math.max(0, Math.floor(input.paceDelayMs ?? 0));
  const ranges: MediaStreamRange[] = [];
  if (input.totalBytes !== undefined && Number.isSafeInteger(input.totalBytes) && input.totalBytes > 0) {
    for (let start = 0; start < input.totalBytes; start += chunkBytes) {
      const end = Math.min(input.totalBytes - 1, start + chunkBytes - 1);
      ranges.push({ start, end, rangeHeader: `bytes=${start}-${end}` });
    }
  }
  return { kind, chunkBytes, maxInFlightChunks, paceDelayMs, ranges };
}

function sleepPaced(ms: number, signal?: AbortSignal): Promise<void> {
  if (ms <= 0 || signal?.aborted) return Promise.resolve();
  return new Promise((resolve) => {
    const finish = (): void => {
      clearTimeout(timer);
      signal?.removeEventListener('abort', finish);
      resolve();
    };
    const timer = setTimeout(finish, ms);
    signal?.addEventListener('abort', finish, { once: true });
  });
}

function concatUint8(parts: readonly Uint8Array[]): Uint8Array {
  let total = 0;
  for (const part of parts) total += part.length;
  const out = new Uint8Array(total);
  let offset = 0;
  for (const part of parts) {
    out.set(part, offset);
    offset += part.length;
  }
  return out;
}

/**
 * Stream a video or image over the relay media proxy in paced HTTP `Range` /
 * `206 Partial Content` chunks, emitting `onFirstChunk` immediately upon chunk 0
 * and automatically falling back to `ProtocolClient.readBlobProgressive` when
 * the HTTP media lane is unavailable or returns 503.
 */
export const MAX_STREAM_TOTAL_BYTES = 256 * 1024 * 1024;
export const MAX_STREAM_ITERATIONS = 4096;

export async function streamMediaRanges(options: {
  route: MediaRouteConfig;
  assetId: string;
  mimeType: string;
  variant?: MediaVariant;
  chunkBytes?: number;
  paceDelayMs?: number;
  maxTotalBytes?: number;
  maxIterations?: number;
  signal?: AbortSignal;
  fetchImpl?: FetchLike;
  blobRef?: BlobRef;
  blobClient?: MediaBlobFallbackClient;
  onFirstChunk?: (event: MediaChunkEvent) => void;
  onChunk?: (event: MediaChunkEvent) => void;
}): Promise<Uint8Array> {
  const variant = options.variant ?? 'original';
  const plan = planMediaStream({
    mimeType: options.mimeType,
    chunkBytes: options.chunkBytes,
    paceDelayMs: options.paceDelayMs,
  });
  const maxTotalBytes = Math.max(
    plan.chunkBytes,
    Math.min(MAX_STREAM_TOTAL_BYTES, Math.floor(options.maxTotalBytes ?? MAX_STREAM_TOTAL_BYTES))
  );
  const maxIterations = Math.max(
    1,
    Math.min(MAX_STREAM_ITERATIONS, Math.floor(options.maxIterations ?? MAX_STREAM_ITERATIONS))
  );
  const url = buildMediaVariantUrl(options.route, options.assetId, variant);
  const fetcher: FetchLike | undefined = options.fetchImpl ?? (typeof fetch === 'function' ? fetch : undefined);

  const fallbackToBlob = async (): Promise<Uint8Array> => {
    if (!options.blobClient || !options.blobRef) {
      throw new Error('Media stream unavailable and no blob fallback was supplied.');
    }
    return options.blobClient.readBlobProgressive(options.blobRef, {
      maxChunkBytes: plan.chunkBytes,
      paceDelayMs: plan.paceDelayMs,
      signal: options.signal,
      onFirstChunk: (bytes, info) =>
        options.onFirstChunk?.({ offset: info.offset, totalBytes: info.totalBytes, bytes, done: info.done }),
      onChunk: (bytes, info) =>
        options.onChunk?.({ offset: info.offset, totalBytes: info.totalBytes, bytes, done: info.done }),
    });
  };

  if (!url || !fetcher) return fallbackToBlob();

  const parts: Uint8Array[] = [];
  let offset = 0;
  let totalBytes: number | null = null;
  let chunkIndex = 0;

  for (;;) {
    if (options.signal?.aborted) throw new Error('Media stream aborted.');
    if (chunkIndex >= maxIterations) {
      throw new Error(`Media stream exceeded maximum chunk iterations (${maxIterations}).`);
    }
    if (chunkIndex > 0 && plan.paceDelayMs > 0) {
      await sleepPaced(plan.paceDelayMs, options.signal);
      if (options.signal?.aborted) throw new Error('Media stream aborted.');
    }

    const end =
      totalBytes !== null ? Math.min(totalBytes - 1, offset + plan.chunkBytes - 1) : offset + plan.chunkBytes - 1;
    const response = await fetcher(url, {
      method: 'GET',
      headers: { Range: `bytes=${offset}-${end}` },
      signal: options.signal,
    });

    if (response.status === 503 && chunkIndex === 0 && options.blobClient && options.blobRef) {
      return fallbackToBlob();
    }
    if (response.status === 416) break;
    if (response.status !== 200 && response.status !== 206) {
      throw new Error(`Media stream failed with HTTP ${response.status}.`);
    }

    const bytes = new Uint8Array(await response.arrayBuffer());
    if (response.status === 200) {
      if (bytes.length > maxTotalBytes) {
        throw new Error(
          `Media stream payload (${bytes.length} bytes) exceeds maximum allowed size (${maxTotalBytes}).`
        );
      }
      const event: MediaChunkEvent = { offset: 0, totalBytes: bytes.length, bytes, done: true };
      if (chunkIndex === 0) options.onFirstChunk?.(event);
      options.onChunk?.(event);
      return bytes;
    }

    // Fail-closed 206 Content-Range validation: prevent infinite loops, byte corruption, and OOM DoS.
    const parsedRange = parseContentRange(response.headers.get('content-range'));
    if (!parsedRange) {
      throw new Error('Media stream 206 response missing or invalid Content-Range header.');
    }
    if (parsedRange.start !== offset) {
      throw new Error(
        `Media stream 206 Content-Range start (${parsedRange.start}) does not match expected offset (${offset}).`
      );
    }
    const expectedSpan = parsedRange.end - parsedRange.start + 1;
    if (bytes.length !== expectedSpan) {
      throw new Error(
        `Media stream 206 body length (${bytes.length}) does not match Content-Range span (${expectedSpan}).`
      );
    }
    if (bytes.length === 0 || bytes.length > plan.chunkBytes) {
      throw new Error(`Media stream 206 chunk size (${bytes.length}) out of bounds (1..${plan.chunkBytes}).`);
    }
    if (parsedRange.total !== null) {
      if (parsedRange.total <= 0 || parsedRange.end >= parsedRange.total || parsedRange.total > maxTotalBytes) {
        throw new Error(`Media stream 206 Content-Range total (${parsedRange.total}) is invalid or exceeds limit.`);
      }
      if (totalBytes !== null && parsedRange.total !== totalBytes) {
        throw new Error(
          `Media stream 206 Content-Range total changed mid-stream (${totalBytes} -> ${parsedRange.total}).`
        );
      }
      totalBytes = parsedRange.total;
    }

    const nextOffset = offset + bytes.length;
    if (nextOffset <= offset || nextOffset > maxTotalBytes) {
      throw new Error(`Media stream exceeded maximum allowed size (${maxTotalBytes} bytes).`);
    }

    parts.push(bytes);
    const chunkOffset = offset;
    offset = nextOffset;
    const done = totalBytes !== null ? offset >= totalBytes : bytes.length < plan.chunkBytes;
    const event: MediaChunkEvent = { offset: chunkOffset, totalBytes, bytes, done };
    if (chunkIndex === 0) options.onFirstChunk?.(event);
    options.onChunk?.(event);
    chunkIndex += 1;
    if (done) break;
  }

  return concatUint8(parts);
}

/**
 * Load an immediate first-frame preview before streaming a full video or image:
 * - Video: prefers lightweight `variant=poster`, then `variant=thumb`, then initial
 *   `Range` head slice (or `readBlobRange` head slice if media lane is unavailable).
 * - Image: prefers `variant=thumb`, then initial `Range` head slice (or `readBlobRange`).
 */
export async function loadFirstFramePreview(options: {
  route: MediaRouteConfig;
  assetId: string;
  mimeType: string;
  previewBytes?: number;
  signal?: AbortSignal;
  fetchImpl?: FetchLike;
  blobRef?: BlobRef;
  blobClient?: MediaBlobFallbackClient;
}): Promise<FirstFramePreviewResult> {
  const kind = classifyMediaKind(options.mimeType);
  const previewBytes = Math.max(1024, Math.floor(options.previewBytes ?? DEFAULT_PREVIEW_RANGE_BYTES));
  const fetcher: FetchLike | undefined = options.fetchImpl ?? (typeof fetch === 'function' ? fetch : undefined);

  if (options.route.supported && options.route.sid && fetcher) {
    const candidates: Array<{ variant: MediaVariant; source: 'poster' | 'thumb' }> =
      kind === 'video'
        ? [
            { variant: 'poster', source: 'poster' },
            { variant: 'thumb', source: 'thumb' },
          ]
        : [{ variant: 'thumb', source: 'thumb' }];

    for (const candidate of candidates) {
      if (options.signal?.aborted) throw new Error('First-frame preview aborted.');
      const url = buildMediaVariantUrl(options.route, options.assetId, candidate.variant);
      if (!url) continue;
      try {
        const res = await fetcher(url, { method: 'GET', signal: options.signal });
        if (res.ok) {
          const bytes = new Uint8Array(await res.arrayBuffer());
          if (bytes.length > 0) {
            return {
              bytes,
              mimeType: res.headers.get('content-type') || 'image/jpeg',
              source: candidate.source,
              complete: true,
            };
          }
        }
      } catch {
        /* try next preview source */
      }
    }

    // Fallback to initial Range slice of original stream so decoders can render frame 0.
    const originalUrl = buildMediaVariantUrl(options.route, options.assetId, 'original');
    if (originalUrl) {
      const res = await fetcher(originalUrl, {
        method: 'GET',
        headers: { Range: `bytes=0-${previewBytes - 1}` },
        signal: options.signal,
      });
      if (res.status === 200 || res.status === 206) {
        const bytes = new Uint8Array(await res.arrayBuffer());
        const range = parseContentRange(res.headers.get('content-range'));
        const complete =
          res.status === 200 || (range?.total !== null && range?.total !== undefined && bytes.length >= range.total);
        return {
          bytes,
          mimeType: res.headers.get('content-type') || options.mimeType,
          source: 'range-head',
          complete,
        };
      }
    }
  }

  if (options.blobClient && options.blobRef) {
    const bytes = await options.blobClient.readBlobRange(
      options.blobRef,
      { offset: 0, length: previewBytes },
      { signal: options.signal }
    );
    return {
      bytes,
      mimeType: options.mimeType,
      source: 'blob-head',
      complete: bytes.length >= options.blobRef.blob.bytes,
    };
  }

  throw new Error('Unable to load first-frame media preview.');
}

/**
 * Extract the first decoded frame from an HTMLVideoElement-like surface as a
 * JPEG data URL when running inside a browser/WebView DOM. Returns null safely
 * in headless/non-DOM environments or when dimensions are unavailable.
 */
export function captureVideoElementFirstFrame(
  video: { readonly videoWidth: number; readonly videoHeight: number },
  createCanvas?: () => {
    width: number;
    height: number;
    getContext(type: '2d'): { drawImage(src: unknown, x: number, y: number, w: number, h: number): void } | null;
    toDataURL(type?: string, quality?: number): string;
  },
  quality = 0.82
): string | null {
  if (!video || video.videoWidth <= 0 || video.videoHeight <= 0) return null;
  const makeCanvas =
    createCanvas ?? (typeof document !== 'undefined' ? () => document.createElement('canvas') : undefined);
  if (!makeCanvas) return null;
  try {
    const canvas = makeCanvas();
    canvas.width = video.videoWidth;
    canvas.height = video.videoHeight;
    const ctx = canvas.getContext('2d');
    if (!ctx) return null;
    ctx.drawImage(video, 0, 0, video.videoWidth, video.videoHeight);
    return canvas.toDataURL('image/jpeg', quality);
  } catch {
    return null;
  }
}
