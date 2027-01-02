// Blob reads (including paced chunked range reads) and paced chunked blob uploads over the protocol client's engine.
import type {
  BlobDescriptor,
  BlobRange,
  BlobRef,
  CallOptions,
  ClientErrorDetail,
  InitializeResponse,
  Json,
  MethodInfo,
  ProgressiveReadOptions,
  PutBlobOptions,
  SentClaim,
} from '../api.ts';
import { blobError, detailOf, fail } from './errors.ts';
import type { CallLimit } from './support.ts';
import { READ_C1 } from './support.ts';
import type { DigestInput } from './values.ts';
import { fromB64, toB64 } from './values.ts';

/** What the blob channel needs of the running engine. */
export interface BlobHost {
  readonly server: InitializeResponse;
  run(
    method: string,
    params: Json,
    info: MethodInfo,
    sync?: (v: Json) => void,
    stay?: boolean,
    onSent?: SentClaim,
    limit?: CallLimit
  ): Promise<Json>;
  bounded<T>(
    method: string,
    timeoutMs: number | undefined,
    opId: string | null,
    start: (limit: CallLimit, abandoned: Promise<ClientErrorDetail>) => Promise<T>,
    signal?: AbortSignal,
    of?: CallLimit
  ): Promise<T>;
}

function paceSleep(ms: number, signal?: AbortSignal): Promise<void> {
  if (!Number.isFinite(ms) || ms <= 0) return Promise.resolve();
  if (signal?.aborted) return Promise.resolve();
  return new Promise((resolve) => {
    const finish = (): void => {
      clearTimeout(timer);
      signal?.removeEventListener('abort', finish);
      resolve();
    };
    const timer = setTimeout(finish, ms);
    timer.unref?.();
    signal?.addEventListener('abort', finish, { once: true });
  });
}

function resolveReadBounds(blobBytes: number, range?: BlobRange): { start: number; end: number } {
  if (!range) return { start: 0, end: blobBytes };
  const offset = range.offset;
  if (!Number.isSafeInteger(offset) || offset < 0 || offset > blobBytes) {
    throw fail({ kind: 'protocolViolation', what: `invalid blob range offset ${String(offset)}` });
  }
  if (range.length === undefined) return { start: offset, end: blobBytes };
  if (!Number.isSafeInteger(range.length) || range.length < 0) {
    throw fail({ kind: 'protocolViolation', what: `invalid blob range length ${String(range.length)}` });
  }
  return { start: offset, end: Math.min(blobBytes, offset + range.length) };
}

function clampChunkSize(requested: number | undefined, serverMax: number): number {
  const max = Math.max(1, serverMax);
  if (requested === undefined) return max;
  if (!Number.isFinite(requested) || requested <= 0) return max;
  return Math.max(1, Math.min(max, Math.floor(requested)));
}

export class BlobChannel {
  private readonly host: BlobHost;

  constructor(host: BlobHost) {
    this.host = host;
  }

  /** `sent` is the first page's frame: the call's own request. When progressive callbacks are
   *  supplied, the first chunk is delivered immediately while remaining pages continue streaming.
   *  Supports optional byte-range reads, bounded in-flight windowing, and per-chunk pacing. */
  async readPages(
    blob: BlobDescriptor,
    stay: boolean,
    sent?: SentClaim,
    progressive?: ProgressiveReadOptions
  ): Promise<Uint8Array> {
    const { start, end } = resolveReadBounds(blob.bytes, progressive?.range);
    if (start >= end) return new Uint8Array(0);

    const page = clampChunkSize(progressive?.maxChunkBytes, this.host.server.limits.maxBlobPageBytes);
    const maxChunks =
      !stay && progressive?.maxInFlightChunks && progressive.maxInFlightChunks > 1
        ? Math.floor(progressive.maxInFlightChunks)
        : 1;
    const maxInFlightBytes =
      !stay && progressive?.maxInFlightBytes && progressive.maxInFlightBytes > 0
        ? Math.floor(progressive.maxInFlightBytes)
        : 0;
    const paceDelayMs =
      progressive?.paceDelayMs && progressive.paceDelayMs > 0 ? Math.floor(progressive.paceDelayMs) : 0;

    const fetchChunk = async (chunkOffset: number, length: number, firstClaim?: SentClaim): Promise<Uint8Array> => {
      const params = { digest: blob.digest, offset: chunkOffset, length };
      let r: Json;
      try {
        r = stay
          ? await this.host.run('blob/read', params, READ_C1, undefined, true, firstClaim)
          : await this.host.bounded(
              'blob/read',
              undefined,
              null,
              (limit) => this.host.run('blob/read', params, READ_C1, undefined, false, firstClaim, limit),
              progressive?.signal
            );
      } catch (e) {
        throw blobError(e);
      }
      const bytes = fromB64((r as unknown as { bytesB64: string }).bytesB64);
      if (bytes.length === 0) throw fail({ kind: 'protocolViolation', what: 'empty blob page' });
      return bytes;
    };

    // Fast path: sequential single-in-flight read (preserves exact legacy behavior + supports range & pacing).
    if (maxChunks <= 1) {
      const parts: Uint8Array[] = [];
      let offset = start;
      let dispatched = 0;
      while (offset < end) {
        if (progressive?.signal?.aborted) {
          throw fail({ kind: 'requestTimeout', method: 'blob/read', sent: offset > start });
        }
        if (dispatched > 0 && paceDelayMs > 0) {
          await paceSleep(paceDelayMs, progressive?.signal);
          if (progressive?.signal?.aborted) {
            throw fail({ kind: 'requestTimeout', method: 'blob/read', sent: offset > start });
          }
        }
        const first = offset === start ? sent : undefined;
        const wanted = Math.min(page, end - offset);
        const bytes = await fetchChunk(offset, wanted, first);
        dispatched += 1;
        const chunkOffset = offset;
        parts.push(bytes);
        offset += bytes.length;
        const info = { offset: chunkOffset, totalBytes: blob.bytes, done: offset >= end };
        if (chunkOffset === start) progressive?.onFirstChunk?.(bytes, info);
        progressive?.onChunk?.(bytes, info);
      }
      return concatChunks(parts, offset - start);
    }

    // Bounded in-flight windowed read: fetches up to `maxChunks` (and `maxInFlightBytes`) concurrently,
    // emitting chunks strictly in ascending offset order so `onFirstChunk` fires as soon as chunk 0 arrives.
    const plannedOffsets: Array<{ offset: number; length: number }> = [];
    for (let o = start; o < end; o += page) {
      plannedOffsets.push({ offset: o, length: Math.min(page, end - o) });
    }
    const completed = new Map<number, Uint8Array>();
    const orderedParts: Uint8Array[] = [];
    const inFlight = new Set<Promise<void>>();
    let inFlightBytes = 0;
    let nextDispatchIndex = 0;
    let nextEmitIndex = 0;
    let firstError: unknown;
    let totalCollected = 0;

    const flushOrdered = (): void => {
      while (nextEmitIndex < plannedOffsets.length) {
        const entry = plannedOffsets[nextEmitIndex];
        if (!entry) break;
        const chunk = completed.get(entry.offset);
        if (!chunk) break;
        completed.delete(entry.offset);
        orderedParts.push(chunk);
        totalCollected += chunk.length;
        const isFirst = nextEmitIndex === 0;
        nextEmitIndex += 1;
        const info = {
          offset: entry.offset,
          totalBytes: blob.bytes,
          done: nextEmitIndex >= plannedOffsets.length,
        };
        if (isFirst) progressive?.onFirstChunk?.(chunk, info);
        progressive?.onChunk?.(chunk, info);
      }
    };

    while (nextEmitIndex < plannedOffsets.length) {
      if (firstError !== undefined) break;
      if (progressive?.signal?.aborted) {
        firstError = fail({ kind: 'requestTimeout', method: 'blob/read', sent: nextDispatchIndex > 0 });
        break;
      }
      while (
        nextDispatchIndex < plannedOffsets.length &&
        firstError === undefined &&
        !progressive?.signal?.aborted &&
        inFlight.size < maxChunks
      ) {
        const nextSpec = plannedOffsets[nextDispatchIndex];
        if (!nextSpec) break;
        if (inFlight.size > 0 && maxInFlightBytes > 0 && inFlightBytes + nextSpec.length > maxInFlightBytes) {
          break;
        }
        if (nextDispatchIndex > 0 && paceDelayMs > 0) {
          await paceSleep(paceDelayMs, progressive?.signal);
          if (progressive?.signal?.aborted) {
            firstError = fail({ kind: 'requestTimeout', method: 'blob/read', sent: nextDispatchIndex > 0 });
            break;
          }
        }
        const idx = nextDispatchIndex++;
        const spec = nextSpec;
        const claim = idx === 0 ? sent : undefined;
        inFlightBytes += spec.length;
        const task: Promise<void> = fetchChunk(spec.offset, spec.length, claim)
          .then(
            (bytes) => {
              completed.set(spec.offset, bytes);
              flushOrdered();
            },
            (err) => {
              if (firstError === undefined) firstError = err;
            }
          )
          .finally(() => {
            inFlightBytes -= spec.length;
            inFlight.delete(task);
          });
        inFlight.add(task);
      }
      if (inFlight.size === 0) break;
      await Promise.race(inFlight);
    }

    if (inFlight.size > 0) {
      await Promise.allSettled(inFlight);
    }
    if (firstError !== undefined) throw firstError;
    return concatChunks(orderedParts, totalCollected);
  }

  readBlob(ref: BlobRef, options?: Pick<CallOptions, 'sent'>): Promise<Uint8Array> {
    return this.readPages(ref.blob, false, options?.sent);
  }

  readBlobProgressive(ref: BlobRef, options?: ProgressiveReadOptions): Promise<Uint8Array> {
    return this.readPages(ref.blob, false, options?.sent, options);
  }

  readBlobRange(ref: BlobRef, range: BlobRange, options?: ProgressiveReadOptions): Promise<Uint8Array> {
    return this.readPages(ref.blob, false, options?.sent, { ...options, range });
  }

  async putBlob(bytes: Uint8Array, mediaType: string, options?: PutBlobOptions): Promise<BlobRef> {
    if (options?.signal?.aborted) {
      throw fail({ kind: 'requestTimeout', method: 'blob/put', sent: false });
    }
    const digest = `sha256:${[...new Uint8Array(await crypto.subtle.digest('SHA-256', bytes as DigestInput))].map((x) => x.toString(16).padStart(2, '0')).join('')}`;
    const chunk = clampChunkSize(options?.maxChunkBytes, this.host.server.limits.maxBlobPutChunkBytes);
    const serverBudget = this.host.server.limits.maxUploadInFlightBytes;
    const serverWindow = Number.isSafeInteger(serverBudget) && serverBudget > 0 ? serverBudget : 0;
    const callerWindow =
      options?.maxInFlightBytes && Number.isFinite(options.maxInFlightBytes) && options.maxInFlightBytes > 0
        ? Math.floor(options.maxInFlightBytes)
        : 0;
    // Never exceed the server's declared in-flight budget; a server stating none stays sequential.
    const window = serverWindow > 0 ? (callerWindow > 0 ? Math.min(serverWindow, callerWindow) : serverWindow) : 0;
    const maxChunks =
      options?.maxInFlightChunks && Number.isFinite(options.maxInFlightChunks) && options.maxInFlightChunks > 0
        ? Math.floor(options.maxInFlightChunks)
        : Number.POSITIVE_INFINITY;
    const paceDelayMs =
      options?.paceDelayMs && Number.isFinite(options.paceDelayMs) && options.paceDelayMs > 0
        ? Math.floor(options.paceDelayMs)
        : 0;
    const cost = (offset: number): number => 4 * Math.ceil(Math.min(chunk, bytes.length - offset) / 3);
    let claimed = false;
    const put = async (offset: number): Promise<number> => {
      const end = Math.min(offset + chunk, bytes.length);
      // The upload is one message: it has left when its last chunk has (Node sends a large message as one application frame split into records,
      // and the call's send completes after the last record, shared/remote-transport.ts splitRemoteTransportPayload / remote-shim-calls.ts:148).
      const claim = end >= bytes.length && !claimed ? options?.sent : undefined;
      if (end >= bytes.length) claimed = true;
      const chunkParams = { digest, offset, bytesB64: toB64(bytes.subarray(offset, end)) };
      await this.host.bounded(
        'blob/put',
        undefined,
        null,
        (limit) => this.host.run('blob/put', chunkParams, READ_C1, undefined, false, claim, limit),
        options?.signal
      );
      return end;
    };
    // The core holds a chunk only at the next byte after those it has, so an acknowledged chunk proves every byte before it is held.
    let stored = 0;
    // The core that acknowledged them: its staging lives only as long as that core instance.
    let heldBy = this.host.server.serverInstanceId;
    let failure = undefined as { error: unknown } | undefined;
    let reordered = false as boolean;
    const offsetRefused = (e: unknown): boolean => {
      const d = detailOf(e);
      return (
        d.kind === 'rpc' &&
        d.reason === 'invalidParams' &&
        (d.data as { path?: unknown } | undefined)?.path === 'offset'
      );
    };
    let inFlight = 0;
    const accepted = (end: number): void => {
      stored = Math.max(stored, end);
      heldBy = this.host.server.serverInstanceId;
      try {
        options?.onChunkAccepted?.();
        options?.onProgress?.({
          uploadedBytes: stored,
          totalBytes: bytes.length,
          inFlightBytes: inFlight,
          done: stored >= bytes.length,
        });
      } catch (e) {
        failure ??= { error: e };
      }
    };
    // Chunks go out in order with up to `window` bytes (and `maxChunks` chunks) unanswered; a core that states none is served one at a time.
    // A chunk the core refuses as out of its order (a retried `inflightLimit` landing behind its successors, or a dispatch that did not
    // keep arrival order) leaves the blob as it was, so the put goes on one chunk at a time from the bytes known held.
    const open = new Set<Promise<void>>();
    let next = 0;
    let more = true;
    let dispatchedCount = 0;
    for (;;) {
      while (
        more &&
        !failure &&
        !reordered &&
        !options?.signal?.aborted &&
        open.size < maxChunks &&
        (open.size === 0 || (window > 0 && inFlight + cost(next) <= window))
      ) {
        if (dispatchedCount > 0 && paceDelayMs > 0) {
          await paceSleep(paceDelayMs, options?.signal);
          if (options?.signal?.aborted) break;
        }
        const offset = next;
        const size = cost(offset);
        inFlight += size;
        dispatchedCount += 1;
        const settled: Promise<void> = put(offset)
          .then(accepted, (e) => {
            if (offsetRefused(e)) reordered = true;
            else failure ??= { error: e };
          })
          .then(() => {
            inFlight -= size;
            open.delete(settled);
          });
        open.add(settled);
        next += chunk;
        more = next < bytes.length;
      }
      if (open.size === 0) break;
      await Promise.race(open);
    }
    if (options?.signal?.aborted && !failure) {
      throw fail({ kind: 'requestTimeout', method: 'blob/put', sent: dispatchedCount > 0 });
    }
    const early = failure as { error: unknown } | undefined;
    if (early) throw early.error;
    for (let offset = reordered ? stored : bytes.length; offset < bytes.length; ) {
      if (options?.signal?.aborted) {
        throw fail({ kind: 'requestTimeout', method: 'blob/put', sent: true });
      }
      if (paceDelayMs > 0) await paceSleep(paceDelayMs, options?.signal);
      let end: number;
      try {
        end = await put(offset);
      } catch (e) {
        // Every byte before `offset` was acknowledged and nothing else is out, so the core refusing this offset no longer holds
        // them. A core started since began with no staging: the upload starts again from the first byte. The core that
        // acknowledged them dropped them to stage other uploads, which a new attempt would meet again: its refusal stands.
        if (offset > 0 && offsetRefused(e) && this.host.server.serverInstanceId !== heldBy) {
          offset = 0;
          continue;
        }
        throw e;
      }
      accepted(end);
      const late = failure as { error: unknown } | undefined;
      if (late) throw late.error;
      offset = end;
    }
    return { blob: { digest, bytes: bytes.length, mediaType } };
  }
}

function concatChunks(parts: readonly Uint8Array[], totalBytes: number): Uint8Array {
  const out = new Uint8Array(totalBytes);
  let at = 0;
  for (const p of parts) {
    out.set(p, at);
    at += p.length;
  }
  return out;
}
