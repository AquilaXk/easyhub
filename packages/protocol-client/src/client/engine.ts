// The protocol client engine's feed folding, thread attaches and subscription lifecycles.
import type {
  AppSnapshotParams,
  CallOptions,
  ClientErrorDetail,
  FeedStamp,
  Json,
  JsonRpcNotification,
  ProtocolClient,
  ResumeOptions,
  ResumeWindow,
  SectionEntry,
  SectionUpdate,
  ServerRequest,
  ServerRequestResolvedParams,
  ThreadResumeResponse,
  ThreadSubscription,
} from '../api.ts';
import { WIRE } from '../api.ts';
import { isScopedMethod, isSectionMethod } from '../method-table.ts';
import { isObj } from '../obj.ts';
import { releaseTranscriptWindow } from '../transcript-window.ts';
import { type ClientFailure, detailOf, fail, isConnectionEnd } from './errors.ts';
import { changesOf, indices, ownKeys, putSection } from './store.ts';
import type { Attach, CallLimit, Pace } from './support.ts';
import {
  INTERNAL,
  firstOf,
  isSmallPositionedSnapshot,
  jsonKey,
  nextMacrotask,
  noPace,
  retainWindow,
  standsAtFeed,
  surfaceOf,
  windowCovers,
} from './support.ts';
import { isBlobStub, isTextMedia, textDecoder } from './values.ts';
import type { FeedHeadsResponse } from '@easyhub/protocol';

import { EngineBase } from './engine-base.ts';

/** The order of feed epochs as this realm first received them, across every client it makes (`StreamPosition.order`). */
let feedEpochOrder = 0;

class Engine extends EngineBase implements ProtocolClient<Json> {
  /** Coalesces missed section/list-row updates arriving during reconnect replay before liveSeq. */
  private readonly replaySections = new Map<string, SectionUpdate>();
  private replayFlushScheduled = false;

  protected override clearReplaySections(): void {
    this.replaySections.clear();
    this.replayFlushScheduled = false;
  }

  private flushReplaySections(): void {
    this.replayFlushScheduled = false;
    if (this.replaySections.size === 0) return;
    const pending = [...this.replaySections.values()];
    this.replaySections.clear();
    for (const u of pending) {
      this.store.emit({ type: 'section', section: u.section, key: u.key ?? null });
    }
  }
  protected onNotification(n: JsonRpcNotification): void {
    const gen = this.generation;
    const f = n.feed;
    if (!f) {
      this.chain = this.chain.then(() => this.deliverConnectionScoped(n, gen));
      return;
    }
    if (isScopedMethod(n.method) && f.id !== WIRE.appFeedId && !this.subs.has(f.id)) {
      this.onScoped(n, f, gen);
      return;
    }
    this.feedEvents++;
    this.pulse();
    const tracked = f.id === WIRE.appFeedId ? this.appSubscribed : this.subs.has(f.id);
    if (tracked || this.held.has(f.id) || this.requestsFor.has(f.id)) this.threadLastEvent.set(f.id, this.feedEvents);
    if (!tracked && !this.held.has(f.id)) return;
    const snapshot = n.method === WIRE.threadSnapshot || n.method === WIRE.appSnapshot;
    const cur = this.recv.get(f.id);
    // A positioned window's change stands at the position the feed has reached and takes no seq of its own.
    const fenced = !snapshot && cur?.epoch === f.epoch && f.seq === cur.seq && f.from === undefined && standsAtFeed(n);
    if (snapshot) this.repeated.delete(f.id);
    else if (!fenced && this.repeats(f, n)) return;
    if (!snapshot && !fenced && (!cur || cur.epoch !== f.epoch || firstOf(f) !== cur.seq + 1)) {
      let feedKind: 'app' | 'thread' | 'control' = 'control';
      if (f.id === WIRE.appFeedId) feedKind = 'app';
      else if (tracked) feedKind = 'thread';
      this.feedGap(n, f, feedKind);
      return;
    }
    const order = this.received(f.id, f.epoch, f.seq);
    if (snapshot) this.awaitingSnapshot.delete(f.id);
    if (!tracked) return; // Held control threads participate in continuity but do not need a fold.
    const tok = this.subToken.get(f.id);
    this.feedChains.set(
      f.id,
      (this.feedChains.get(f.id) ?? Promise.resolve()).then(() => this.fold(n, f, snapshot, gen, tok, order))
    );
  }

  /** Records the position received on `feedId`; its epoch's order is a new one the first time the epoch is seen. */
  protected received(feedId: string, epoch: string, seq: number): number {
    const cur = this.recv.get(feedId);
    const order = cur?.epoch === epoch ? cur.order : ++feedEpochOrder;
    this.recv.set(feedId, { epoch, seq, order });
    return order;
  }

  /** A scoped feed has no store: its notifications are events. The first one seen (or `feed/snapshot`) sets the position; after that
   * the feed must run on without a gap, as a thread feed does. */
  protected onScoped(n: JsonRpcNotification, f: FeedStamp, gen: number): void {
    if (n.method === 'feed/snapshot') this.repeated.delete(f.id);
    else if (this.repeats(f, n)) return;
    const cur = this.recv.get(f.id);
    if (n.method !== 'feed/snapshot' && cur && (cur.epoch !== f.epoch || firstOf(f) !== cur.seq + 1)) {
      this.feedGap(n, f, 'scoped');
      return;
    }
    this.received(f.id, f.epoch, f.seq);
    if (n.method === 'feed/snapshot') this.awaitingSnapshot.delete(f.id);
    this.feedChains.set(
      f.id,
      (this.feedChains.get(f.id) ?? Promise.resolve()).then(async () => {
        const failed: ClientErrorDetail[] = [];
        let resolved: Json;
        try {
          resolved = await this.resolveBlobs(n.params ?? null, failed, this.pace());
        } catch {
          return; // the connection ended; the next generation re-attaches
        }
        if (gen !== this.generation) return;
        for (const error of failed) this.emit({ type: 'blobUnavailable', feed: f, error });
        this.emit({ type: 'notification', notification: { ...n, params: resolved } });
      })
    );
  }

  /** The approval card of a thread derives from pending server requests, so their changes notify that thread's store listeners. */
  protected touchSurface(r: ServerRequest): void {
    const threadId = surfaceOf(r);
    if (this.store.threads.has(threadId)) this.store.emit({ type: 'thread', threadId });
  }

  /** Lays what the request book changed into the folds that show it, then tells each of those threads once, with every thread of
   *  `touched` (one whose pending requests changed): a request's end shows in the update that takes its card away. `except`: the
   *  thread whose fold is being committed, which took the book in already and is told by its commit. */
  protected showBook(touched: readonly string[], except?: string): void {
    const threads = new Set([...touched, ...(this.book?.changed() ?? [])]);
    if (except !== undefined) threads.delete(except);
    for (const threadId of threads) {
      const entry = this.store.threads.get(threadId);
      if (!entry) continue;
      const state = this.book ? this.book.shown(threadId, entry.state) : entry.state;
      if (state !== entry.state) this.store.threads.set(threadId, { ...entry, state });
      this.store.emit({ type: 'thread', threadId });
    }
  }

  /** Whether this client follows `threadId` (subscribed, or folded), so a request's end has a fold to show in. */
  protected follows(threadId: string): boolean {
    return this.subs.has(threadId) || this.store.threads.has(threadId);
  }

  /** `requests` are no longer held: the book keeps nothing of them for a thread no fold of this client shows. */
  protected forgetUnfollowed(requests: readonly ServerRequest[]): void {
    for (const r of requests)
      for (const threadId of new Set([(r.params as { threadId: string }).threadId, surfaceOf(r)]))
        if (!this.follows(threadId)) this.book?.forget(threadId);
  }

  protected deliverConnectionScoped(n: JsonRpcNotification, gen: number): void {
    if (gen !== this.generation) return;
    if (n.method === WIRE.serverRequestResolved) {
      const p = n.params as ServerRequestResolvedParams;
      const gone = this.serverRequests.get(jsonKey(p.requestId));
      this.serverRequests.delete(jsonKey(p.requestId));
      this.book?.ended(p.requestId, gone, p.resolution as unknown as Json, false);
      if (gone) {
        this.showBook([surfaceOf(gone)]);
        this.forgetUnfollowed([gone]);
      } else this.showBook([]);
      this.emit({ type: 'serverRequestResolved', params: p });
    } else this.emit({ type: 'notification', notification: n });
  }

  /** The core accepted this client's answer to a question (`thread/approval/answer`): the question is no longer open, and the
   *  book holds the decision it carried, in the same update that takes its card away. The core's `serverRequest/resolved`
   *  follows. Another request's card stays until that resolution. */
  protected answerAccepted(params: Json, reply: Json): void {
    if ((reply as { accepted?: unknown } | null)?.accepted !== true) return;
    const { threadId, approvalId, result } = params as { threadId?: unknown; approvalId?: unknown; result?: Json };
    for (const [key, r] of this.serverRequests) {
      if (String(r.id) !== approvalId || (r.params as { threadId?: unknown }).threadId !== threadId) continue;
      if (r.method !== 'item/tool/requestUserInput') return;
      this.serverRequests.delete(key);
      this.book?.ended(r.id, r, { kind: 'decided', decision: result ?? null }, true);
      this.showBook([surfaceOf(r)]);
      this.forgetUnfollowed([r]);
      return;
    }
  }

  /** The connection and the subscription a fold began under are still the current ones. */
  protected current(feedId: string, gen: number, tok: number | undefined): boolean {
    return gen === this.generation && this.subToken.get(feedId) === tok;
  }

  protected async fold(
    n: JsonRpcNotification,
    f: FeedStamp,
    snapshot: boolean,
    gen: number,
    tok: number | undefined,
    order: number
  ): Promise<void> {
    if (snapshot && f.id === WIRE.appFeedId) return this.foldAppSnapshot(n, f, gen, tok);
    const failed: ClientErrorDetail[] = [];
    const smallPositioned = snapshot && isSmallPositionedSnapshot(n.params ?? null);
    let resolved: JsonRpcNotification;
    try {
      resolved = {
        ...n,
        params: await this.resolveBlobs(n.params ?? null, failed, smallPositioned ? noPace : this.pace()),
      };
    } catch {
      return; // the connection ended; the next generation re-attaches
    }
    if (!this.current(f.id, gen, tok)) return;
    for (const error of failed) this.emit({ type: 'blobUnavailable', feed: f, error });
    if (f.id === WIRE.appFeedId) return this.foldApp(resolved, f);
    const prev = this.store.threads.get(f.id);
    const params = resolved.params ?? null;
    let state: Json;
    try {
      if (snapshot) {
        // Folded in budgeted steps; `prev` stays in the store, whole, until the swap below.
        const folded = await this.initialState(params, f.id, gen, tok);
        if (!folded) return; // the connection ended, or the subscription was replaced or dropped, meanwhile
        state = folded.state;
      } else if (!prev) return;
      else state = this.reducer ? this.reducer.apply(prev.state, resolved) : prev.state;
    } catch (e) {
      // A reducer that throws leaves the fold unknown: drop the connection so the ladder re-attaches from a snapshot.
      return this.violation(1002, `reducer failed on ${f.id}: ${String(e)}`, 'reducer failed');
    }
    // The awaits above leave microtask gaps in which an unsubscribe or a resubscribe can run: the identity is checked again here,
    // in the same synchronous block as the swap, so an abandoned fold can never commit.
    if (!this.current(f.id, gen, tok)) return;
    // Every fold the thread commits, a snapshot's included, shows what the request book holds for it.
    try {
      if (this.book) state = this.book.folded(f.id, state);
    } catch (e) {
      return this.violation(1002, `reducer failed on ${f.id}: ${String(e)}`, 'reducer failed');
    }
    this.store.threads.set(f.id, { feed: f, order, state });
    this.showBook([], f.id);
    if (snapshot) {
      const built = tok === undefined ? undefined : this.tokenWindow.get(tok);
      if (built) this.foldedWindow.set(f.id, built);
      else this.foldedWindow.delete(f.id);
      const subId = tok === undefined ? undefined : this.tokenSubId.get(tok);
      if (subId !== undefined) this.foldedSubId.set(f.id, subId);
      else this.foldedSubId.delete(f.id);
      if (tok !== undefined) {
        this.tokenWindow.delete(tok);
        this.tokenSubId.delete(tok);
      }
    }
    const attach = this.resuming.get(f.id);
    if (snapshot && attach && attach.token === tok) {
      attach.owes = false;
      this.resuming.delete(f.id);
    }
    const boundary = this.replayThrough.get(f.id);
    const replayComplete = typeof boundary === 'number' && f.seq >= boundary;
    if (replayComplete) this.replayThrough.delete(f.id);
    this.store.emit({ type: 'thread', threadId: f.id, ...(replayComplete ? { replayComplete: true } : {}) });
  }

  /** `reducer.initial(params)`, stepped when the reducer can (see `ThreadReducer.initialSteps`); null when the connection ended meanwhile. */
  protected async initialState(
    params: Json,
    feedId: string,
    gen: number,
    tok: number | undefined
  ): Promise<{ state: Json } | null> {
    const reducer = this.reducer;
    if (!reducer) return { state: params };
    if (!reducer.initialSteps || isSmallPositionedSnapshot(params)) {
      return this.current(feedId, gen, tok) ? { state: reducer.initial(params) } : null;
    }
    const steps = reducer.initialSteps(params);
    const pace = this.pace();
    for (;;) {
      for (let wait = pace(); wait; wait = pace()) {
        await wait;
        if (!this.current(feedId, gen, tok)) return null;
      }
      const r = steps.next();
      if (r.done) return this.current(feedId, gen, tok) ? { state: r.value } : null;
    }
  }

  protected foldApp(n: JsonRpcNotification, f: FeedStamp): void {
    const liveSeq = this.store.liveSeq;
    const isReplay = liveSeq !== undefined && f.seq < liveSeq;
    if (isSectionMethod(n.method)) {
      const update = n.params as unknown as SectionUpdate;
      if (isReplay) {
        this.store.app = f;
        if (putSection(this.store.sectionMap, update)) {
          this.replaySections.set(`${update.section}\0${update.key ?? ''}`, update);
          if (!this.replayFlushScheduled) {
            this.replayFlushScheduled = true;
            nextMacrotask(() => this.flushReplaySections());
          }
        }
        return;
      }
      // Flush coalesced missed updates while appLive() is still false before applying the first live update.
      this.flushReplaySections();
      this.store.app = f;
      this.store.applySection(update);
      return;
    }
    this.flushReplaySections();
    this.store.app = f;
    this.emit({ type: 'notification', notification: n });
  }

  protected async foldAppSnapshot(
    n: JsonRpcNotification,
    f: FeedStamp,
    gen: number,
    tok: number | undefined
  ): Promise<void> {
    const failed: ClientErrorDetail[] = [];
    const staged = new Map<string, Map<string, SectionEntry>>();
    const pace = this.pace();
    try {
      for (const u of (n.params as unknown as AppSnapshotParams).sections) {
        for (let wait = pace(); wait; wait = pace()) await wait;
        const value = u.value === undefined ? undefined : await this.resolveBlobs(u.value, failed, pace);
        if (!this.current(f.id, gen, tok)) return;
        putSection(staged, value === undefined ? u : { ...u, value });
      }
    } catch {
      return; // the connection ended; the next generation re-attaches
    }
    if (!this.current(f.id, gen, tok)) return;
    for (const error of failed) this.emit({ type: 'blobUnavailable', feed: f, error });
    // Committed at once: the content and the resume cursor are the snapshot's. What listeners are owed for it is the store's, and
    // survives a disconnect (see announce).
    const old = this.store.sectionMap;
    this.store.sectionMap = staged;
    this.store.app = f;
    this.store.owed ??= [];
    this.store.owed.push(changesOf(old, staged));
    await this.announce(gen, tok, pace);
  }

  protected async announce(gen: number, tok: number | undefined, pace: Pace = this.pace()): Promise<void> {
    const owed = this.store.owed;
    if (!owed) return;
    while (owed.length) {
      for (let wait = pace(); wait; wait = pace()) {
        await wait;
        if (!this.current(WIRE.appFeedId, gen, tok)) return;
      }
      const head = owed[0];
      if (!head) break;
      const r = head.next();
      if (r.done) owed.shift();
      else if (r.value) this.store.emit({ type: 'section', section: r.value.section, key: r.value.key });
    }
    this.store.owed = null;
    this.store.emit({ type: 'appSnapshot' });
  }

  /** After the app subscription is restored: finish the announcements a lost connection left owed, before any newer notification. */
  protected completeAnnouncements(): void {
    if (!this.store.owed) return;
    const gen = this.generation;
    const tok = this.subToken.get(WIRE.appFeedId);
    this.feedChains.set(
      WIRE.appFeedId,
      (this.feedChains.get(WIRE.appFeedId) ?? Promise.resolve()).then(() => this.announce(gen, tok))
    );
  }

  /** Replaces every text stub by its content, in place: the parsed frame is the client's own, so there is no second copy beside it.
   * A stub that cannot be read stays a stub and its error is appended to `failed`; only the end of the connection aborts the whole
   * resolution. Every child visited is a unit of the turn's budget. */
  protected async resolveBlobs(v: Json, failed: ClientErrorDetail[], pace: Pace): Promise<Json> {
    if (typeof v !== 'object' || v === null) return v;
    if (isBlobStub(v)) {
      if (!isTextMedia(v.blob.mediaType)) return v as unknown as Json;
      try {
        return textDecoder.decode(await this.blobs.readPages(v.blob, true));
      } catch (e) {
        const d = detailOf(e);
        if (isConnectionEnd(d)) throw e;
        failed.push(d);
        return v as unknown as Json;
      }
    }
    const holder = v as Record<string, Json>;
    for (const k of Array.isArray(v) ? indices(v.length) : ownKeys(holder)) {
      if ((++this.visited & 63) === 0) for (let wait = pace(); wait; wait = pace()) await wait;
      const child = holder[k] as Json;
      if (typeof child !== 'object' || child === null) continue;
      const resolved = await this.resolveBlobs(child, failed, pace);
      if (resolved !== child)
        Object.defineProperty(holder, k, { value: resolved, writable: true, enumerable: true, configurable: true });
    }
    return v;
  }

  protected resumeParams(threadId: string, window: ResumeWindow, snapshot: boolean): Json {
    const prev = snapshot ? undefined : this.store.threads.get(threadId);
    const prevWindow = this.foldedWindow.get(threadId);
    const positioned = this.o.positionedTranscripts === true && isObj(window) && 'lastItems' in window;
    const prevSubId = positioned ? this.foldedSubId.get(threadId) : undefined;
    const held = positioned && prev && isObj(prev.state) && isObj(prev.state.held) ? prev.state.held : undefined;
    const windowVersion = typeof held?.version === 'number' ? held.version : undefined;
    const resumeFrom =
      prev && prevWindow && !this.cursorReset.has(threadId)
        ? {
            epoch: prev.feed.epoch,
            seq: prev.feed.seq,
            window: prevWindow,
            ...(prevSubId !== undefined && windowVersion !== undefined
              ? { subscriptionId: prevSubId, windowVersion }
              : {}),
          }
        : undefined;
    return {
      threadId,
      window,
      ...(resumeFrom ? { resumeFrom } : {}),
      ...(positioned ? { positionedWindow: true } : {}),
    } as unknown as Json;
  }
  protected appParams(): Json {
    const a = this.cursorReset.has(WIRE.appFeedId) ? undefined : this.store.app;
    return (a ? { resumeFrom: { epoch: a.epoch, seq: a.seq } } : {}) as unknown as Json;
  }
  protected attached(feedId: string, r: Json, window?: ResumeWindow): void {
    const s = (r as unknown as ThreadResumeResponse).subscription;
    // The core kept the subscription this feed is delivered on (it names the same one): the lane runs on. What was received
    // and what is being folded stand, and nothing is delivered twice. Only the id says so, never a position.
    if (s.id !== undefined && this.subId.get(feedId) === s.id) return;
    if (s.id === undefined) this.subId.delete(feedId);
    else this.subId.set(feedId, s.id);
    if (window && s.mode === 'replay') {
      if (s.id !== undefined) this.foldedSubId.set(feedId, s.id);
      else this.foldedSubId.delete(feedId);
    }
    // A reply that arrives after its feed already ran past the position it names is a stale read: it resets nothing, so the
    // events already received stay in order (the transcript is the feed's, not the reply's). A replay then repeats them: the core
    // replaced the subscription that delivered them, and the new one starts at `startSeq` (`repeated`). A snapshot resets the position.
    this.repeated.delete(feedId);
    const ahead = this.recv.get(feedId);
    if (ahead && ahead.epoch === s.epoch && ahead.seq >= s.startSeq) {
      if (s.mode === 'replay') this.repeated.set(feedId, { next: s.startSeq, through: ahead.seq });
      return;
    }
    if (window) {
      const boundary = s.liveSeq - 1;
      const folded = this.store.threads.get(feedId)?.feed;
      if (s.mode === 'replay' && !Number.isSafeInteger(s.liveSeq)) {
        this.replayThrough.set(feedId, null);
      } else if (
        s.mode === 'replay' &&
        boundary >= s.startSeq &&
        (folded?.epoch !== s.epoch || folded.seq < boundary)
      ) {
        this.replayThrough.set(feedId, boundary);
      } else this.replayThrough.delete(feedId);
    }
    this.received(feedId, s.epoch, s.startSeq - 1);
    if (s.mode === 'snapshot') this.awaitingSnapshot.add(feedId);
    else this.awaitingSnapshot.delete(feedId);
    if (feedId === WIRE.appFeedId) this.store.liveSeq = s.liveSeq ?? s.startSeq;
    this.dropToken(feedId);
    const token = ++this.tokenSeq;
    this.subToken.set(feedId, token);
    if (window && s.mode === 'snapshot') {
      this.tokenWindow.set(token, window);
      if (s.id !== undefined) this.tokenSubId.set(token, s.id);
    }
  }

  /** The feed's subscription token and the window its snapshot would have folded go together. */
  protected dropToken(feedId: string): void {
    const token = this.subToken.get(feedId);
    if (token !== undefined) {
      this.tokenWindow.delete(token);
      this.tokenSubId.delete(token);
    }
    this.subToken.delete(feedId);
  }

  resumeThread(threadId: string, window: ResumeWindow, options?: ResumeOptions): Promise<ThreadResumeResponse> {
    return this.requestResume(threadId, window, options);
  }

  protected effectiveResumeWindow(
    threadId: string,
    window: ResumeWindow,
    follow: boolean | undefined,
    current: Attach | undefined
  ): ResumeWindow {
    const requested =
      current?.window ?? this.subs.get(threadId) ?? this.lostWindows.get(threadId) ?? this.foldedWindow.get(threadId);
    if (follow && requested && !('none' in requested) && !windowCovers(window, requested)) window = requested;
    window = retainWindow(window, this.lostWindows.get(threadId));
    window = retainWindow(window, this.foldedWindow.get(threadId));
    window = retainWindow(window, this.subs.get(threadId));
    return retainWindow(window, current?.window);
  }

  protected requestResume(
    threadId: string,
    window: ResumeWindow,
    options?: ResumeOptions,
    restoring = false
  ): Promise<ThreadResumeResponse> {
    const current = this.resuming.get(threadId);
    if (!restoring) window = this.effectiveResumeWindow(threadId, window, options?.follow, current);
    if (current && !current.done) {
      // One attach of a thread is out at a time, whoever asks and for whatever window: a caller it answers waits for it.
      if (windowCovers(current.window, window)) return this.awaitAttach(current, options, false);
      // A join never yields less than was asked: more than the attach in flight brings is asked once that one has ended,
      // never beside it.
      const asked = window;
      return this.bounded(
        'thread/resume',
        options?.timeoutMs,
        null,
        async (limit, abandoned) => {
          await current.outcome.catch(() => undefined);
          if (limit.expired) throw fail({ kind: 'requestTimeout', method: 'thread/resume', sent: false });
          const left = new AbortController();
          void abandoned.then(() => left.abort());
          return this.requestResume(
            threadId,
            asked,
            { ...options, timeoutMs: undefined, signal: left.signal },
            restoring
          );
        },
        options?.signal,
        current.limit
      );
    }
    // Answered, its snapshot not folded yet: a caller that only needs the thread followed sends nothing.
    const answered = options?.force ? undefined : current;
    if (answered && windowCovers(answered.window, window) && (options?.join || windowCovers(window, answered.window)))
      return this.awaitAttach(answered, options, false);

    const params = this.resumeParams(threadId, window, options?.force === true && this.awaitingSnapshot.has(threadId));
    let departed!: (sent: Promise<void>) => void;
    const sent = new Promise<void>((resolve) => (departed = resolve));
    void sent.catch(() => undefined);
    let quit!: (error: ClientFailure) => void;
    const ended = new Promise<never>((_, reject) => (quit = reject));
    ended.catch(() => undefined);
    let ownerLeft!: (cause: ClientErrorDetail) => void;
    const abandoned = new Promise<ClientErrorDetail>((resolve) => (ownerLeft = resolve));
    const limit: CallLimit = { method: 'thread/resume', expired: false, sent: false, ended };
    const generation = this.generation;
    const work = async (): Promise<ThreadResumeResponse> => {
      // Register the attach before any transport can answer it.
      await Promise.resolve();
      if (restoring && generation !== this.generation) throw fail({ kind: 'connectionLost' });
      const r = (await this.run(
        'thread/resume',
        params,
        INTERNAL,
        (v) => {
          // The thread was lost while the request was out: its answer cannot revive it.
          if (attach.ended) return;
          this.answered(threadId, attach, v);
          if (!restoring) {
            this.subs.set(threadId, retainWindow(window, this.subs.get(threadId)));
            this.lostWindows.delete(threadId);
          }
        },
        restoring,
        (frame) => {
          departed(frame);
          options?.sent?.(frame);
        },
        limit
      )) as unknown as ThreadResumeResponse;
      // A replay an older core could not bound is resolved before the attach is: a phase of this attach, not another one.
      if (
        r.subscription.mode === 'replay' &&
        !Number.isSafeInteger(r.subscription.liveSeq) &&
        this.subs.has(threadId) &&
        this.replayThrough.get(threadId) === null
      ) {
        await this.resolveLegacyReplay(threadId, attach, r.subscription, generation, abandoned);
      }
      return r;
    };
    const attach: Attach = {
      window,
      sent,
      limit,
      outcome: Promise.race([work(), ended]),
      owes: false,
      done: false,
      ended: false,
      waiters: 0,
      ownerLeft,
      end(detail) {
        if (attach.done || attach.ended) return;
        attach.ended = true;
        limit.expired = true;
        quit(fail(detail));
      },
    };
    this.resuming.set(threadId, attach);
    const settled = (answered: boolean): void => {
      attach.done = true;
      // What stays of an answered attach is the snapshot it owes, until that is folded. A held control thread is never
      // folded: nothing later ends its entry.
      const owes = answered && attach.owes && !this.held.has(threadId);
      if (!owes && this.resuming.get(threadId) === attach) this.resuming.delete(threadId);
    };
    attach.outcome.then(
      () => settled(true),
      () => settled(false)
    );
    return this.awaitAttach(attach, options, true);
  }

  /** An attach's answer applied: the subscription it names, and whether a snapshot of that subscription is now owed. */
  protected answered(threadId: string, attach: Attach, r: Json): void {
    const before = this.subToken.get(threadId);
    this.attached(threadId, r, attach.window);
    const token = this.subToken.get(threadId);
    if (token !== undefined) attach.token = token;
    attach.owes = token !== before && (r as unknown as ThreadResumeResponse).subscription.mode === 'snapshot';
  }

  /** One caller's wait for an attach: its own bound or signal ends that wait and nothing else, except that a request nobody
   *  waits for any more is not written (or written again), and that the caller who started the attach owns the resolution of
   *  a legacy replay (`resolveLegacyReplay`). */
  protected awaitAttach(
    attach: Attach,
    options: ResumeOptions | undefined,
    own: boolean
  ): Promise<ThreadResumeResponse> {
    // A joiner's frame is the one in flight: it has left when that one has.
    if (!own) options?.sent?.(attach.sent);
    attach.waiters += 1;
    return this.bounded(
      'thread/resume',
      options?.timeoutMs,
      null,
      (_limit, abandoned) => {
        void abandoned.then((cause) => {
          attach.waiters -= 1;
          if (own) attach.ownerLeft(cause);
          if (attach.waiters === 0 && !attach.limit.sent)
            attach.end({ kind: 'requestTimeout', method: 'thread/resume', sent: false });
        });
        return attach.outcome;
      },
      options?.signal,
      attach.limit
    );
  }

  /** The second phase of an attach an older core answered with a replay that names no live boundary: the head is asked
   *  (`feed/heads`), and an unusable one is replaced by a snapshot of the thread, requested under the same attach. Throws as
   *  that phase failed: the attach is then not a followed thread. */
  protected async resolveLegacyReplay(
    threadId: string,
    attach: Attach,
    subscription: ThreadResumeResponse['subscription'],
    generation: number,
    abandoned: Promise<ClientErrorDetail>
  ): Promise<void> {
    const { window } = attach;
    const pending = () =>
      !attach.ended &&
      this.current(threadId, generation, attach.token) &&
      this.subs.has(threadId) &&
      this.replayThrough.get(threadId) === null;
    let quit: ClientErrorDetail | undefined;
    const givenUp = abandoned.then((detail) => {
      quit = detail;
      throw fail(detail);
    });
    givenUp.catch(() => undefined);
    let head: FeedHeadsResponse['positions'][number] | undefined;
    try {
      const reply = (await Promise.race([
        this.bounded('feed/heads', undefined, null, (limit) =>
          this.run('feed/heads', { feedIds: [threadId] }, INTERNAL, undefined, true, undefined, limit)
        ),
        givenUp,
      ])) as unknown as FeedHeadsResponse;
      [head] = reply.positions;
    } catch (error) {
      if (quit) {
        if (pending()) this.loseThread(threadId, window, quit);
        throw error;
      }
      const detail = detailOf(error);
      if (
        detail.kind !== 'rpc' ||
        (detail.code !== -32601 && detail.code !== -32603 && detail.reason !== 'methodNotFound')
      )
        return;
    }
    if (!pending()) return;
    if (head?.epoch === subscription.epoch && Number.isSafeInteger(head.seq) && head.seq >= subscription.startSeq - 1) {
      const fold = this.store.threads.get(threadId)?.feed;
      if (fold?.epoch === head.epoch && fold.seq >= head.seq) {
        this.replayThrough.delete(threadId);
        this.store.emit({ type: 'thread', threadId, replayComplete: true });
      } else {
        this.replayThrough.set(threadId, head.seq);
      }
      return;
    }

    // Read the bounded tail as a fresh snapshot of this already-followed thread. Outside a reconnect restore it is registered
    // as one, so unsubscribe convergence also accounts for a recovery that was in flight when the view left.
    const mine = {};
    const registered = !this.restoring.has(threadId);
    if (registered) {
      this.restoring.set(threadId, mine);
      this.restoreStarts++;
    }
    let failure: { error: unknown } | undefined;
    try {
      await Promise.race([
        this.run(
          'thread/resume',
          this.resumeParams(threadId, window, true),
          INTERNAL,
          (v) => {
            if (!attach.ended) this.answered(threadId, attach, v);
          },
          true,
          undefined,
          attach.limit
        ),
        givenUp,
      ]);
    } catch (error) {
      failure = { error };
    }
    // Keep the requested window for Retry, but never offer the unconfirmed cursor again.
    const lost = failure !== undefined && pending();
    // A lost thread's restore registration ended with it: what was registered here reports only its own end.
    const reports = registered && this.restoring.get(threadId) === mine;
    if (reports) this.restoring.delete(threadId);
    if (lost) this.loseThread(threadId, window, detailOf(failure?.error));
    else if (reports && generation === this.generation) {
      this.store.emit({
        type: 'subscription',
        feedId: threadId,
        state: this.subs.has(threadId) ? 'restored' : 'cancelled',
      });
    }
    // The attach ends as its fallback did: an unresolved replay is never a followed thread.
    if (failure) throw failure.error;
  }
  /** `ProtocolClient.reopenThread`. */
  reopenThread(threadId: string, window: ResumeWindow, options?: ResumeOptions): Promise<ThreadResumeResponse> {
    const out = this.resuming.get(threadId);
    const desired = this.subs.get(threadId) ?? out?.window;
    if (desired)
      this.loseThread(threadId, desired, {
        kind: 'requestTimeout',
        method: 'thread/resume',
        sent: out ? out.limit.sent : true,
      });
    return this.requestResume(threadId, window, options);
  }
  /** `ProtocolClient.whenThreadSettled`. */
  async whenThreadSettled(threadId: string): Promise<boolean> {
    // An unsubscribe produces no fold, loss or connection change: it ends the wait itself.
    let gone = false;
    let leave = (): void => undefined;
    const left = new Promise<void>((resolve) => (leave = resolve));
    const onLeft = (id: string): void => {
      if (id !== threadId) return;
      gone = true;
      leave();
    };
    this.unsubscribed.add(onLeft);
    try {
      for (;;) {
        if (gone) return false;
        const attach = this.resuming.get(threadId);
        if (attach && !attach.done) {
          await Promise.race([attach.outcome, left]);
          continue;
        }
        if (!attach && !this.awaitingSnapshot.has(threadId) && !this.replayThrough.has(threadId)) return true;
        // Owed by an answered attach: the fold that brings it, the thread's loss or the end of the connection is next.
        await new Promise<void>((resolve, reject) => {
          const settle = (error?: ClientFailure): void => {
            offStore();
            offEvents();
            if (error) reject(error);
            else resolve();
          };
          const offStore = this.store.subscribe((change) => {
            if (change.type === 'thread' && change.threadId === threadId) settle();
            else if (change.type === 'subscription' && change.feedId === threadId && change.state === 'lost')
              settle(fail(change.error ?? { kind: 'connectionLost' }));
          });
          const offEvents = this.on((event) => {
            if (event.type === 'status' && event.status.state !== 'ready') settle(fail({ kind: 'connectionLost' }));
          });
          void left.then(() => settle());
        });
      }
    } finally {
      this.unsubscribed.delete(onLeft);
    }
  }
  async confirmFeeds(feedIds: readonly string[]): Promise<boolean> {
    const generation = this.generation;
    // Positions received while the request was out count too. A relay pong says nothing about these heads.
    const { feedIds: active, positions } = (await this.bounded('feed/heads', undefined, null, (limit) =>
      this.run('feed/heads', {}, INTERNAL, undefined, true, undefined, limit)
    )) as unknown as FeedHeadsResponse;
    if (generation !== this.generation || !active || active.length !== positions.length) return false;
    const live = new Set(active);
    return (
      feedIds.every((id) => live.has(id)) &&
      positions.every((head, i) => {
        const id = active[i];
        if (id === undefined) return false;
        const received = this.recv.get(id);
        return (
          head !== null && !this.awaitingSnapshot.has(id) && received?.epoch === head.epoch && received.seq >= head.seq
        );
      })
    );
  }
  /** Whether this client follows `threadId` (a `thread/resume` it sent was answered; it resumes the thread again after each
   *  reconnect, until `unsubscribeThread` or `subscriptionLost`); whether its resume of the thread after a reconnect is in
   *  flight (it ends with the `subscription` store change, restored or lost, or with the connection; until then the core may
   *  attach the thread after an unsubscribe it already answered); `restoresStarted`, the client's count of restores started
   *  of any thread (so a restore of this thread that was in flight at any point between two reads shows as `restoring` in
   *  the first or as a changed count, however it ended; a restore of another thread may show too, which only costs a
   *  redundant request, and nothing is kept per thread once it is neither followed nor restoring); and the number of its
   *  current transport connection: the core's subscriptions of a connection end with that connection. A fold in the store
   *  is no such proof. */
  threadSubscription(threadId: string): ThreadSubscription {
    return {
      followed: this.subs.has(threadId),
      held: this.held.has(threadId),
      restoring: this.restoring.has(threadId),
      snapshotPending: this.resuming.has(threadId) || this.awaitingSnapshot.has(threadId),
      replayPending: this.replayThrough.has(threadId),
      restoresStarted: this.restoreStarts,
      connection: this.generation,
      ...(this.subId.has(threadId) ? { subscriptionId: this.subId.get(threadId) } : {}),
    };
  }
  async unsubscribeThread(threadId: string, options?: Pick<CallOptions, 'sent'>): Promise<void> {
    this.subs.delete(threadId);
    this.lostWindows.delete(threadId);
    this.cursorReset.delete(threadId);
    this.releaseHeld(threadId);
    this.dropToken(threadId);
    this.recv.delete(threadId);
    this.repeated.delete(threadId);
    this.awaitingSnapshot.delete(threadId);
    this.replayThrough.delete(threadId);
    this.resuming.delete(threadId);
    this.subId.delete(threadId);
    this.store.threads.delete(threadId);
    this.book?.forget(threadId);
    this.foldedWindow.delete(threadId);
    this.foldedSubId.delete(threadId);
    this.feedChains.delete(threadId);
    if (!this.requestsFor.has(threadId)) this.threadLastEvent.delete(threadId);
    releaseTranscriptWindow(this as never, threadId);
    for (const told of [...this.unsubscribed]) told(threadId);
    await this.run('thread/unsubscribe', { threadId }, INTERNAL, undefined, false, options?.sent);
  }
  async subscribeApp(options?: Pick<CallOptions, 'sent'>): Promise<void> {
    await this.run(
      'app/subscribe',
      this.appParams(),
      INTERNAL,
      (v) => {
        this.attached(WIRE.appFeedId, v);
        this.appSubscribed = true;
      },
      false,
      options?.sent
    );
  }
}

export { Engine };
