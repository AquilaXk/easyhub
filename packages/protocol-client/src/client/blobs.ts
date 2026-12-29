// Blob reads and chunked blob uploads over the protocol client's engine.
import type {
  BlobDescriptor,
  BlobRef,
  CallOptions,
  ClientErrorDetail,
  InitializeResponse,
  Json,
  MethodInfo,
  ProgressiveReadOptions,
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

export class BlobChannel {
  private readonly host: BlobHost;

  constructor(host: BlobHost) {
    this.host = host;
  }

  /** `sent` is the first page's frame: the call's own request. When progressive callbacks are
   *  supplied, the first chunk is delivered immediately while remaining pages continue streaming. */
  async readPages(
    blob: BlobDescriptor,
    stay: boolean,
    sent?: SentClaim,
    progressive?: Pick<ProgressiveReadOptions, 'onFirstChunk' | 'onChunk' | 'signal'>
  ): Promise<Uint8Array> {
    const page = this.host.server.limits.maxBlobPageBytes;
    const parts: Uint8Array[] = [];
    let offset = 0;
    while (offset < blob.bytes) {
      if (progressive?.signal?.aborted) {
        throw fail({ kind: 'requestTimeout', method: 'blob/read', sent: offset > 0 });
      }
      const params = { digest: blob.digest, offset, length: Math.min(page, blob.bytes - offset) };
      let r: Json;
      try {
        const first = offset === 0 ? sent : undefined;
        r = stay
          ? await this.host.run('blob/read', params, READ_C1, undefined, true, first)
          : await this.host.bounded(
              'blob/read',
              undefined,
              null,
              (limit) => this.host.run('blob/read', params, READ_C1, undefined, false, first, limit),
              progressive?.signal
            );
      } catch (e) {
        throw blobError(e);
      }
      const bytes = fromB64((r as unknown as { bytesB64: string }).bytesB64);
      if (bytes.length === 0) throw fail({ kind: 'protocolViolation', what: 'empty blob page' });
      const chunkOffset = offset;
      parts.push(bytes);
      offset += bytes.length;
      const info = { offset: chunkOffset, totalBytes: blob.bytes, done: offset >= blob.bytes };
      if (chunkOffset === 0) progressive?.onFirstChunk?.(bytes, info);
      progressive?.onChunk?.(bytes, info);
    }
    const out = new Uint8Array(offset);
    let at = 0;
    for (const p of parts) {
      out.set(p, at);
      at += p.length;
    }
    return out;
  }
  readBlob(ref: BlobRef, options?: Pick<CallOptions, 'sent'>): Promise<Uint8Array> {
    return this.readPages(ref.blob, false, options?.sent);
  }
  readBlobProgressive(ref: BlobRef, options?: ProgressiveReadOptions): Promise<Uint8Array> {
    return this.readPages(ref.blob, false, options?.sent, options);
  }

  async putBlob(
    bytes: Uint8Array,
    mediaType: string,
    options?: Pick<CallOptions, 'sent'> & { onChunkAccepted?(): void }
  ): Promise<BlobRef> {
    const digest = `sha256:${[...new Uint8Array(await crypto.subtle.digest('SHA-256', bytes as DigestInput))].map((x) => x.toString(16).padStart(2, '0')).join('')}`;
    const chunk = this.host.server.limits.maxBlobPutChunkBytes;
    const budget = this.host.server.limits.maxUploadInFlightBytes;
    const window = Number.isSafeInteger(budget) && budget > 0 ? budget : 0;
    const cost = (offset: number): number => 4 * Math.ceil(Math.min(chunk, bytes.length - offset) / 3);
    let claimed = false;
    const put = async (offset: number): Promise<number> => {
      const end = Math.min(offset + chunk, bytes.length);
      // The upload is one message: it has left when its last chunk has (Node sends a large message as one application frame split into records,
      // and the call's send completes after the last record, shared/remote-transport.ts splitRemoteTransportPayload / remote-shim-calls.ts:148).
      const claim = end >= bytes.length && !claimed ? options?.sent : undefined;
      if (end >= bytes.length) claimed = true;
      const chunkParams = { digest, offset, bytesB64: toB64(bytes.subarray(offset, end)) };
      await this.host.bounded('blob/put', undefined, null, (limit) =>
        this.host.run('blob/put', chunkParams, READ_C1, undefined, false, claim, limit)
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
    const accepted = (end: number): void => {
      stored = Math.max(stored, end);
      heldBy = this.host.server.serverInstanceId;
      try {
        options?.onChunkAccepted?.();
      } catch (e) {
        failure ??= { error: e };
      }
    };
    // Chunks go out in order with up to `maxUploadInFlightBytes` of base64 unanswered; a core that states none is served one at a time.
    // A chunk the core refuses as out of its order (a retried `inflightLimit` landing behind its successors, or a dispatch that did not
    // keep arrival order) leaves the blob as it was, so the put goes on one chunk at a time from the bytes known held.
    const open = new Set<Promise<void>>();
    let inFlight = 0;
    let next = 0;
    let more = true;
    for (;;) {
      while (more && !failure && !reordered && (open.size === 0 || (window > 0 && inFlight + cost(next) <= window))) {
        const offset = next;
        const size = cost(offset);
        inFlight += size;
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
    const early = failure as { error: unknown } | undefined;
    if (early) throw early.error;
    for (let offset = reordered ? stored : bytes.length; offset < bytes.length; ) {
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
