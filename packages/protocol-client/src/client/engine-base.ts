// The protocol client's engine base: connection ladder, wire frames and call dispatch (feeds extend it in engine.ts).
import type {
  BlobRange,
  BlobRef,
  CallOptions,
  ClientErrorDetail,
  ClientEvent,
  ConnectOptions,
  ConnectionStatus,
  FeedStamp,
  InitializeResponse,
  Json,
  JsonRpcErrorBody,
  JsonRpcNotification,
  MethodInfo,
  ProgressiveReadOptions,
  PutBlobOptions,
  RequestBook,
  RequestClass,
  RequestId,
  ResumeOptions,
  ResumeWindow,
  SentClaim,
  ServerRequest,
  ServerRequestAnswer,
  StreamPosition,
  ThreadReducer,
  ThreadResumeResponse,
  TransportSink,
  TransportWriter,
} from '../api.ts';
import { WIRE } from '../api.ts';
import { isKnownNotification, isOfferedRequest, methodInfo } from '../method-table.ts';
import { createLinkLog } from '../link-log.mjs';
import { DEFAULT_REQUEST_TIMEOUT_MS } from '../request-limits.ts';
import { LinkHealth } from '../health.ts';
import { releaseTranscriptWindow } from '../transcript-window.ts';
import { BlobChannel } from './blobs.ts';
import { type ClientFailure, detailOf, fail, isConnectionEnd, rpcFailure } from './errors.ts';
import { OpBook } from './ops.ts';
import { Store } from './store.ts';
import type { Attach, CallLimit, Pace, SentAt, Waiter } from './support.ts';
import {
  FEED_GONE,
  INTERNAL,
  classes,
  drain,
  firstOf,
  isolated,
  jsonKey,
  nextMacrotask,
  startsControlThread,
  standsAtFeed,
  validErrorBody,
  validFeed,
} from './support.ts';
import { ladderDelay, textEncoder, uuidv7 } from './values.ts';

interface Pending {
  readonly cls: RequestClass | undefined;
  readonly resolve: (v: Json) => void;
  readonly reject: (e: ClientFailure) => void;
  /** Runs inside frame handling, before the next frame is processed. */
  readonly sync?: (v: Json) => void;
}

abstract class EngineBase {
  readonly store = new Store();
  server!: InitializeResponse;
  status: ConnectionStatus = { state: 'reconnecting', attempt: 0 };

  protected writer: TransportWriter | null = null;
  protected connSeq = 0;
  protected nextRequestId = 1;
  protected readonly pending = new Map<RequestId, Pending>();
  /** Timed-out request ids pruned from `pending` so late server replies do not trigger 1002 violations. */
  protected readonly timedOutIds = new Set<RequestId>();
  protected generation = 0;
  /** How many pending requests are the health machine's own probes. */
  protected probesOut = 0;
  protected readonly listeners = new Set<(e: ClientEvent) => void>();
  protected readonly subs = new Map<string, ResumeWindow>();
  /** A refused restore can drop the subscription without dropping the reader's requested window. */
  protected readonly lostWindows = new Map<string, ResumeWindow>();
  /** Threads this client started as `kind: "control"` (the reply to `thread/start` subscribed this connection to them): resumed
   *  after each reconnect like `subs`, but never folded (their frames are not tracked), until `unsubscribeThread` or lost. */
  protected readonly held = new Map<string, ResumeWindow>();
  /** The resume of each held thread after the latest reconnect, while it is in flight: a request naming the thread waits for it. */
  protected readonly heldRestoring = new Map<string, { done: Promise<ClientErrorDetail | undefined>; end(): void }>();
  /** The threads whose resume after a reconnect (`restoreThread`) is in flight; each entry is that restore's own token. */
  protected readonly restoring = new Map<string, object>();
  /** The number of restores (`restoreThread`) started on this client, of any thread. */
  protected restoreStarts = 0;
  protected appSubscribed = false;
  /** The latest `thread/resume` this client sent of each thread whose snapshot is not folded yet (a replay's reply folds nothing, so
   *  it leaves no entry): a caller that only needs the thread followed joins it instead of sending a second resume, which would replace
   *  the first subscription and have the core encode the whole snapshot again. */
  protected readonly resuming = new Map<string, Attach>();
  /** The id of the core subscription each feed is delivered on, as its attach answered it. An answer naming the same id
   *  carries that lane on: nothing of the feed's position changes. */
  protected readonly subId = new Map<string, string>();
  protected readonly awaitingSnapshot = new Set<string>();
  /** A null boundary is a legacy replay whose authoritative head is not known yet. */
  protected readonly replayThrough = new Map<string, number | null>();
  /** The window each thread's folded state (the one in `store.threads`) was built from. A reply that acknowledges a larger window
   *  is not that state until its snapshot is folded, so a resume after a disconnect claims this window, never the acknowledged one. */
  protected readonly foldedWindow = new Map<string, ResumeWindow>();
  /** The window a subscription token's snapshot will fold in. */
  protected readonly tokenWindow = new Map<number, ResumeWindow>();
  /** The core subscription id whose positioned grant matches `store.threads`; survives disconnect so a positioned resume can replay. */
  protected readonly foldedSubId = new Map<string, string>();
  /** The subscription id a token's snapshot will commit to `foldedSubId`. */
  protected readonly tokenSubId = new Map<number, string>();
  /** The feeds whose resume cursor the core refused (`cursorInvalidated`): attached whole until one is answered. */
  protected readonly cursorReset = new Set<string>();
  protected readonly serverRequests = new Map<string, ServerRequest>();
  protected readonly recv = new Map<string, { epoch: string; seq: number; order: number }>();
  /** A replay answered at or before the position already received (`attached`): the core's new subscription repeats `next..=through`,
   *  which the subscription it replaced delivered before the answer (or, `resumeFrom` being the folded position, before the request).
   *  Those frames are dropped in order, never folded twice; the first frame outside the range ends it. */
  protected readonly repeated = new Map<string, { next: number; through: number }>();
  /** Orders connection-scoped notifications. */
  protected chain: Promise<void> = Promise.resolve();
  /** Orders the folds of one feed. */
  protected readonly feedChains = new Map<string, Promise<void>>();
  /** Told each thread `unsubscribeThread` lets go: the waits for its transcript (`whenThreadSettled`). */
  protected readonly unsubscribed = new Set<(threadId: string) => void>();
  protected responses = 0;
  protected classResponses = classes();
  protected feedEvents = 0;
  protected readonly threadLastEvent = new Map<string, number>();
  /** The requests naming a thread that still await their answer: its last-event mark stays for them (windowFull retries on it). */
  protected readonly requestsFor = new Map<string, number>();
  protected wake: Array<() => void> = [];
  protected readyWaiters: Array<{ ok: () => void; err: (e: ClientFailure) => void }> = [];
  private looping = false;
  protected everReady = false;
  /** When this client's link last became ready, and when it last went down (wall clock, for the host's link log). */
  protected readyAt = 0;
  protected downAt = 0;
  protected terminal: ClientErrorDetail | undefined;
  protected readonly reducer: ThreadReducer<Json> | undefined;
  protected readonly book: RequestBook<Json> | undefined;
  protected readonly o: ConnectOptions<Json>;
  protected readonly budgetMs: number;
  protected readonly now: () => number;
  protected readonly yieldTurn: () => Promise<void>;
  protected turnStart = 0;
  protected visited = 0;
  /** Identity of the current subscription of each feed: a fold that began under another one never commits. */
  protected readonly subToken = new Map<string, number>();
  protected tokenSeq = 0;

  /** Link life-cycle lines for the host's log (`link-log.mjs`): counts, ids and times only; it cannot throw into the link. */
  protected readonly diag: (event: string, fields?: Record<string, unknown>) => void;
  protected readonly ops: OpBook;
  protected readonly blobs: BlobChannel;

  protected abstract forgetUnfollowed(requests: readonly ServerRequest[]): void;
  protected abstract touchSurface(r: ServerRequest): void;
  protected abstract requestResume(
    threadId: string,
    window: ResumeWindow,
    options?: ResumeOptions,
    restoring?: boolean
  ): Promise<ThreadResumeResponse>;
  protected abstract dropToken(feedId: string): void;
  protected abstract appParams(): Json;
  protected abstract attached(feedId: string, r: Json, window?: ResumeWindow): void;
  protected abstract completeAnnouncements(): void;
  protected abstract onNotification(n: JsonRpcNotification): void;
  protected abstract answerAccepted(params: Json, reply: Json): void;

  constructor(options: ConnectOptions<Json>) {
    const engine = this;
    this.ops = new OpBook({
      get terminal() {
        return engine.terminal;
      },
      run: (method, params, info, sync, stay, onSent, limit) =>
        engine.run(method, params, info, sync, stay, onSent, limit),
      holdStarted: (reply, subscribed) => engine.holdStarted(reply, subscribed),
    });
    this.blobs = new BlobChannel({
      get server() {
        return engine.server;
      },
      run: (method, params, info, sync, stay, onSent, limit) =>
        engine.run(method, params, info, sync, stay, onSent, limit),
      bounded: <T>(
        method: string,
        timeoutMs: number | undefined,
        opId: string | null,
        start: (limit: CallLimit, abandoned: Promise<ClientErrorDetail>) => Promise<T>,
        signal?: AbortSignal,
        of?: CallLimit
      ) => engine.bounded(method, timeoutMs, opId, start, signal, of),
    });
    this.o = options;
    this.diag = createLinkLog(options.onDiagnostic);
    this.health = new LinkHealth(
      {
        ready: () => this.status.state === 'ready' && this.writer !== null,
        pending: () => this.pending.size - this.probesOut,
        connection: () => this.connSeq,
        probe: (sent) => this.probe(sent),
        // The transport's own receive chain: authentication and assembly already accepted.
        settle: async () => {
          await this.writer?.settled?.();
        },
        drop: (reason) => this.dropLink(1000, reason),
        diag: (event, fields) => this.diag(event, { linkSeq: this.connSeq, ...fields }),
      },
      this.o.health
    );
    this.reducer = options.threadReducer;
    this.book = options.threadReducer?.requestBook?.();
    this.budgetMs = options.turn?.budgetMs ?? 8;
    this.now = options.turn?.now ?? (() => performance.now());
    this.yieldTurn = options.turn?.yieldTurn ?? (() => new Promise<void>((r) => nextMacrotask(r)));
  }

  /** Whether the turn's budget is spent. The first to ask in a turn is told it is not, so every turn runs a unit
   *  whatever the budget. */
  protected overBudget(): boolean {
    if (this.turnFresh) {
      this.turnFresh = false;
      return false;
    }
    return this.now() - this.turnStart > this.budgetMs;
  }
  protected turnFresh = false;
  /** The turn whose budget `turnStart` measures, while it lasts: frames arriving later in the same loop turn share that budget
   *  instead of each starting one. It ends at the next macrotask. */
  protected turnOpen = 0;
  protected turnSeq = 0;
  protected readonly inbox: Array<{ conn: number; text: string | null }> = [];
  protected draining = false;
  protected startTurn(): void {
    this.turnStart = this.now();
    this.turnFresh = false;
    const turn = ++this.turnSeq;
    this.turnOpen = turn;
    nextMacrotask(() => {
      if (this.turnOpen === turn) this.turnOpen = 0;
    });
  }
  protected openTurn(): void {
    if (this.turnOpen === 0) this.startTurn();
  }
  /** Folds waiting for the next loop turn: the ones that ran no unit since they last waited, and the ones that did. */
  protected readonly unserved: Waiter[] = [];
  protected readonly served: Waiter[] = [];
  protected pace(): Pace {
    let ran = false;
    return () => {
      if (!this.overBudget()) {
        ran = true;
        return undefined;
      }
      const waiting = new Promise<void>((resume, fail) => {
        const owed = this.unserved.length + this.served.length > 0;
        (ran ? this.served : this.unserved).push({ resume, fail });
        // The yield is owed once per turn, by the first to wait.
        if (owed) return;
        const all = () => [...this.unserved.splice(0), ...this.served.splice(0)];
        new Promise<void>((yielded) => yielded(this.yieldTurn())).then(
          () => {
            this.startTurn();
            this.turnFresh = true;
            for (const fold of all()) fold.resume();
          },
          (error: unknown) => {
            for (const fold of all()) fold.fail(error);
          }
        );
      });
      ran = false;
      return waiting;
    };
  }

  // ── lifecycle ──

  async start(): Promise<void> {
    // The ladder's own steps and delays, before the first ready connection: a refusal that only a new version fixes ends it.
    const until = this.o.firstConnectDeadlineMs === undefined ? undefined : Date.now() + this.o.firstConnectDeadlineMs;
    for (let attempt = 0; ; attempt++) {
      try {
        await this.establish(this.o.firstConnectDeadlineMs);
        break;
      } catch (e) {
        this.writer?.close(1000, 'handshake failed');
        this.writer = null;
        const delay = ladderDelay(attempt, this.o.random(), this.o.ladder);
        if (
          detailOf(e).kind === 'versionRefused' ||
          (!this.o.keepTryingFirstConnect && (until === undefined || Date.now() + delay >= until))
        )
          throw e;
        await this.o.clock.sleep(delay);
      }
    }
    this.everReady = true;
    this.readyAt = Date.now();
    this.setStatus({ state: 'ready', serverInstanceId: this.server.serverInstanceId });
    this.diag('link-open', { linkSeq: this.connSeq });
  }

  protected async establish(ms: number | undefined): Promise<void> {
    await this.openTransport();
    const attempt = this.handshake();
    if (ms === undefined) return attempt;
    attempt.catch(() => {});
    let timer: ReturnType<typeof setTimeout> | undefined;
    const expired = new Promise<never>((_, reject) => {
      timer = setTimeout(
        () => {
          this.connSeq++;
          const w = this.writer;
          this.writer = null;
          w?.close(1000, 'connect timed out');
          for (const p of drain(this.pending)) p.reject(fail({ kind: 'connectionLost' }));
          reject(fail({ kind: 'requestTimeout', method: 'initialize', sent: true }));
        },
        Math.max(0, ms)
      );
    });
    try {
      await Promise.race([attempt, expired]);
    } finally {
      clearTimeout(timer);
    }
  }

  protected async openTransport(): Promise<void> {
    const conn = ++this.connSeq;
    let early: { code: number; reason: string } | undefined;
    const sink: TransportSink = {
      frame: (t) => {
        if (conn === this.connSeq) this.arrive(conn, t);
      },
      progress: () => {
        if (conn === this.connSeq) this.health.progress();
      },
      closed: (code, reason) => {
        if (conn !== this.connSeq) return;
        if (this.writer === null) early = { code, reason };
        // Frames that arrived before the close are handled before it.
        else if (this.inbox.length > 0) this.inbox.push({ conn, text: null });
        else this.onClosed();
      },
    };
    const w = await this.o.connector.open(this.o.target, sink);
    if (conn !== this.connSeq) {
      // The attempt was abandoned while the dial was still out: its late socket is closed, never adopted.
      w.close(1000, 'abandoned');
      throw fail({ kind: 'connectionLost' });
    }
    if (early) throw fail({ kind: 'connectionLost' });
    this.writer = w;
  }

  protected async handshake(): Promise<void> {
    let result: Json;
    try {
      result = await this.rpc('initialize', { clientInfo: this.o.clientInfo, capabilities: this.o.capabilities });
    } catch (e) {
      const d = detailOf(e);
      if (d.kind === 'rpc' && (d.data?.reason === 'clientOutdated' || d.data?.reason === 'serverOutdated')) {
        throw fail({
          kind: 'versionRefused',
          reason: d.data.reason,
          serverVersion: d.data.serverVersion,
          clientVersion: d.data.clientVersion,
        });
      }
      if (d.kind === 'rpc' && d.data?.reason === 'unsupportedFeature') {
        throw fail({
          kind: 'versionRefused',
          reason: 'unsupportedFeature',
          serverVersion: d.data.serverVersion,
          clientVersion: d.data.clientVersion,
          missingFeatures: d.data.missingFeatures,
        });
      }
      throw e;
    }
    this.server = result as unknown as InitializeResponse;
    this.send({ method: 'initialized' });
  }

  protected setStatus(status: ConnectionStatus): void {
    this.status = status;
    if (status.state === 'ready') {
      for (const w of this.readyWaiters.splice(0)) w.ok();
    }
    this.emit({ type: 'status', status });
  }

  protected onClosed(): void {
    this.writer = null;
    this.health.stop();
    this.generation++;
    this.recv.clear();
    this.repeated.clear();
    this.timedOutIds.clear();
    this.clearReplaySections();
    this.awaitingSnapshot.clear();
    this.replayThrough.clear();
    this.resuming.clear();
    this.subId.clear();
    this.tokenWindow.clear();
    this.tokenSubId.clear();
    this.feedChains.clear();
    const dropped = [...this.serverRequests.values()];
    this.serverRequests.clear();
    this.book?.dropped(dropped);
    this.forgetUnfollowed(dropped);
    for (const r of dropped) this.touchSurface(r);
    const lost = drain(this.pending);
    // A thread attached without a `thread/resume` (`thread/start`) is in the store but not in `subs`: the ladder cannot restore it.
    this.diag('link-down', {
      linkSeq: this.connSeq,
      openMs: this.readyAt ? Date.now() - this.readyAt : 0,
      ownerClosed: Boolean(this.terminal),
      threadsFollowed: this.subs.size,
      threadsNotRestorable: [...this.store.threads.keys()].filter((id) => !this.subs.has(id)).length,
      appSubscribed: this.appSubscribed,
      requestsFailed: lost.length,
      serverRequestsDropped: dropped.length,
    });
    this.downAt = Date.now();
    for (const p of lost) p.reject(fail({ kind: 'connectionLost' }));
    this.pulse();
    if (this.terminal || !this.everReady || this.looping) return;
    this.looping = true;
    void this.reconnectLoop();
  }

  protected async reconnectLoop(): Promise<void> {
    let attempt = 0;
    while (!this.terminal) {
      this.setStatus({ state: 'reconnecting', attempt });
      await this.o.clock.sleep(ladderDelay(attempt, this.o.random(), this.o.ladder));
      if (this.terminal) return;
      try {
        await this.openTransport();
        await this.handshake();
      } catch (e) {
        const d = detailOf(e);
        if (d.kind === 'versionRefused') {
          this.writer?.close(1000, 'version refused');
          this.writer = null;
          this.looping = false;
          this.terminate(d);
          return;
        }
        this.writer?.close(1000, 'attempt failed');
        this.writer = null;
        attempt++;
        continue;
      }
      this.looping = false;
      this.readyAt = Date.now();
      this.setStatus({ state: 'ready', serverInstanceId: this.server.serverInstanceId });
      this.diag('link-reconnected', {
        linkSeq: this.connSeq,
        attempts: attempt + 1,
        downMs: Date.now() - this.downAt,
        threadsToRestore: this.subs.size,
        appToRestore: this.appSubscribed,
      });
      // The connection is usable now. Each subscription and each scope's reconciliation proceeds independently.
      // The connection this restore belongs to is fixed now: a later reconnect advances `connSeq` before this settles.
      const restoring = this.connSeq;
      void this.restoreSubscriptions().then((outcome) =>
        this.diag('link-restore-settled', { linkSeq: restoring, ...outcome })
      );
      this.ops.reconcileOps();
      return;
    }
  }

  protected restoreSubscriptions(): Promise<{
    threadsRestored: number;
    threadsLost: number;
    threadsFailed: number;
    appRestored: boolean;
  }> {
    // Started in the same turn as the status change to ready, so a request waiting for readiness finds the restore registered.
    const held = [...this.held].map(([threadId, window]) => this.restoreHeld(threadId, window));
    const threads = [...this.subs].map(([threadId, window]) => this.restoreThread(threadId, window));
    const app = this.appSubscribed ? this.restoreApp() : Promise.resolve(false);
    return Promise.all([Promise.all(threads), app, Promise.all(held)]).then(([done, appRestored]) => ({
      threadsRestored: done.filter((o) => o === 'restored').length,
      threadsLost: done.filter((o) => o === 'lost').length,
      threadsFailed: done.filter((o) => o === 'failed').length,
      appRestored,
    }));
  }

  /** A subscription's restore after a reconnect, until the core answers it. Only a refusal that says the feed is gone ends it
   *  (the returned detail); the end of the connection is the ladder's business (`'ended'`). A cursor the core no longer honours
   *  is dropped and the feed is attached whole. Transient refusals are retried on this leg before recycling it. */
  protected async restoreRun(
    feedId: string,
    resume: () => Promise<unknown>,
    held: () => boolean
  ): Promise<'done' | 'ended' | ClientErrorDetail> {
    const generation = this.generation;
    for (let attempt = 0; generation === this.generation && !this.terminal && held(); attempt++) {
      try {
        await resume();
        if (generation !== this.generation) return 'ended';
        this.cursorReset.delete(feedId);
        return 'done';
      } catch (e) {
        const d = detailOf(e);
        if (generation !== this.generation || !held()) return 'ended';
        if (d.kind !== 'rpc') {
          // The peer may still attach a request whose answer we never saw. Do not race it with another attach on this link.
          if (!isConnectionEnd(d)) this.dropLink(1000, 'feed restore failed');
          return 'ended';
        }
        if (d.reason !== undefined && FEED_GONE.has(d.reason)) {
          this.cursorReset.delete(feedId);
          return d;
        }
        if (d.reason === 'cursorInvalidated' && !this.cursorReset.has(feedId)) this.cursorReset.add(feedId);
        else if (attempt >= 2) {
          this.dropLink(1000, 'feed restore refused');
          return 'ended';
        }
        await this.o.clock.sleep(ladderDelay(attempt, this.o.random(), this.o.ladder));
      }
    }
    return 'ended';
  }

  protected async restoreThread(threadId: string, window: ResumeWindow): Promise<'restored' | 'lost' | 'failed'> {
    const generation = this.generation;
    const mine = {};
    this.restoring.set(threadId, mine);
    this.restoreStarts += 1;
    const settled = (): void => {
      if (this.restoring.get(threadId) === mine) this.restoring.delete(threadId);
    };
    const outcome = await this.restoreRun(
      threadId,
      () => this.requestResume(threadId, window, undefined, true),
      () => this.subs.get(threadId) === window
    );
    // The thread was lost while this restore was out (`loseThread` ended its registration): that loss was its end, and
    // whatever the thread is now belongs to a later open, which this restore reports nothing of.
    const owned = this.restoring.get(threadId) === mine;
    settled();
    if (!owned) return generation === this.generation ? 'lost' : 'failed';
    const followed = this.subs.get(threadId);
    if (generation === this.generation && followed && (outcome === 'done' || followed !== window)) {
      this.store.emit({ type: 'subscription', feedId: threadId, state: 'restored' });
      return 'restored';
    }
    if (generation === this.generation && !followed) {
      this.store.emit({ type: 'subscription', feedId: threadId, state: 'cancelled' });
    }
    if (typeof outcome === 'string' || generation !== this.generation || followed !== window) return 'failed';
    this.loseThread(threadId, window, outcome);
    return 'lost';
  }

  /** The one end of a thread that is not followed, reported once. It ends the ownership of whatever attach or restore of the
   *  thread is out (its waiters are rejected with the loss, its request is not written or written again, and its answer, when
   *  it comes, changes nothing), invalidates the folds under way, and keeps the window that was wanted but no cursor: the
   *  next resume is a new request for a snapshot. */
  protected loseThread(threadId: string, window: ResumeWindow, outcome: ClientErrorDetail): void {
    this.resuming.get(threadId)?.end(outcome);
    this.resuming.delete(threadId);
    this.restoring.delete(threadId);
    this.subId.delete(threadId);
    this.awaitingSnapshot.delete(threadId);
    this.recv.delete(threadId);
    this.cursorReset.delete(threadId);
    if (outcome.kind === 'rpc' && outcome.reason !== undefined && FEED_GONE.has(outcome.reason)) {
      this.lostWindows.delete(threadId);
    } else {
      this.lostWindows.set(threadId, window);
    }
    this.subs.delete(threadId);
    this.dropToken(threadId);
    this.repeated.delete(threadId);
    this.replayThrough.delete(threadId);
    this.store.threads.delete(threadId);
    this.book?.forget(threadId);
    this.foldedWindow.delete(threadId);
    this.foldedSubId.delete(threadId);
    // A fold of the lost subscription may wait on a read that is never answered: the next open does not queue behind it.
    this.feedChains.delete(threadId);
    if (!this.requestsFor.has(threadId)) this.threadLastEvent.delete(threadId);
    releaseTranscriptWindow(this as never, threadId);
    this.emit({ type: 'subscriptionLost', threadId, error: outcome });
    this.store.emit({ type: 'subscription', feedId: threadId, state: 'lost', error: outcome });
  }
  /** A control thread the core no longer has (restarted, or swept during a long disconnect) is dropped from `held`; the end of the
   *  connection leaves it held for the next reconnect. */
  protected restoreHeld(threadId: string, window: ResumeWindow): Promise<ClientErrorDetail | undefined> {
    let end = (): void => undefined;
    const ended = new Promise<undefined>((resolve) => (end = () => resolve(undefined)));
    const entry = { done: undefined as unknown as Promise<ClientErrorDetail | undefined>, end };
    const resume = (async (): Promise<ClientErrorDetail | undefined> => {
      try {
        const outcome = await this.restoreRun(
          threadId,
          () => this.requestResume(threadId, window, undefined, true),
          () => this.held.get(threadId) === window
        );
        if (outcome === 'done' || outcome === 'ended' || this.held.get(threadId) !== window) return undefined;
        this.held.delete(threadId);
        return outcome;
      } finally {
        if (this.heldRestoring.get(threadId) === entry) this.heldRestoring.delete(threadId);
      }
    })();
    // A waiter ends with the resume, or when the hold is dropped (`unsubscribeThread`) or the client closes, whichever is first.
    // The resume itself ends as any request does: with its answer, or with the connection.
    entry.done = Promise.race([resume, ended]);
    this.heldRestoring.set(threadId, entry);
    return entry.done;
  }
  /** Resolves once this client is ready and no resume of `threadId` is in flight: the point from which a held thread is, or is not,
   *  subscribed on the current connection (`threadSubscription(id).held`). Rejects when the client is closed, and with `requestTimeout`
   *  when the bound the caller gave ends first: the wait is part of the call that needs the thread. Without one it has no limit. */
  whenHeldSettled(threadId: string, options?: Pick<CallOptions, 'timeoutMs'>): Promise<void> {
    const settled = async (limit?: CallLimit): Promise<void> => {
      const unlessEnded = <T>(wait: Promise<T>): Promise<T> =>
        limit?.ended ? Promise.race([wait, limit.ended]) : wait;
      for (;;) {
        await unlessEnded(this.whenReady(limit?.ended));
        const restoring = this.heldRestoring.get(threadId);
        if (!restoring || limit?.expired) return;
        await unlessEnded(restoring.done);
      }
    };
    return options?.timeoutMs === undefined
      ? settled()
      : this.bounded('thread/resume', options.timeoutMs, null, settled);
  }
  protected async restoreApp(): Promise<boolean> {
    const outcome = await this.restoreRun(
      WIRE.appFeedId,
      () =>
        this.bounded('app/subscribe', undefined, null, (limit) =>
          this.run(
            'app/subscribe',
            this.appParams(),
            INTERNAL,
            (r) => {
              this.attached(WIRE.appFeedId, r);
              this.completeAnnouncements();
            },
            true,
            undefined,
            limit
          )
        ),
      () => this.appSubscribed
    );
    if (outcome === 'done') {
      this.store.emit({ type: 'subscription', feedId: WIRE.appFeedId, state: 'restored' });
      return true;
    }
    if (outcome === 'ended') return false;
    this.appSubscribed = false;
    this.dropToken(WIRE.appFeedId);
    this.emit({ type: 'subscriptionLost', threadId: WIRE.appFeedId, error: outcome });
    this.store.emit({ type: 'subscription', feedId: WIRE.appFeedId, state: 'lost', error: outcome });
    return false;
  }

  protected terminate(detail: ClientErrorDetail): void {
    this.terminal = detail;
    this.health.stop();
    this.timedOutIds.clear();
    this.clearReplaySections();
    for (const p of drain(this.pending)) p.reject(fail(detail));
    this.ops.rejectAll(detail);
    this.feedChains.clear();
    this.threadLastEvent.clear();
    this.tokenWindow.clear();
    this.tokenSubId.clear();
    for (const threadId of [...this.held.keys(), ...this.heldRestoring.keys()]) this.releaseHeld(threadId);
    for (const w of this.readyWaiters.splice(0)) w.err(fail(detail));
    this.pulse();
    this.setStatus({ state: 'closed', reason: detail });
  }

  async close(): Promise<void> {
    if (this.terminal) return;
    const w = this.writer;
    this.terminate({ kind: 'clientClosed' });
    this.writer = null;
    w?.close(1000, 'client closed');
  }

  // ── wire ──

  protected send(frame: Record<string, unknown>, sent?: SentClaim): void {
    const w = this.writer;
    if (!w) throw fail({ kind: 'connectionLost' });
    const text = JSON.stringify(frame);
    // The peer closes the connection (1009) on a text frame over its inbound limit, dropping every subscription and
    // everything the host holds; a frame it would refuse is never put on the wire. `server` is unset for `initialize` itself.
    const limit = this.server?.limits?.maxInboundFrameBytes;
    // A UTF-8 character is at most 3 bytes per UTF-16 unit, so a short enough text needs no encoding to be measured.
    if (limit !== undefined && text.length * 3 > limit) {
      const bytes = textEncoder.encode(text).byteLength;
      if (bytes > limit)
        throw fail({
          kind: 'protocolViolation',
          what: `frame of ${bytes} bytes is over maxInboundFrameBytes ${limit}`,
        });
    }
    w.send(text, sent);
  }

  protected rpc(
    method: string,
    params: Json | undefined,
    cls?: RequestClass,
    sync?: (v: Json) => void,
    sent?: SentClaim,
    limit?: CallLimit
  ): Promise<Json> {
    return new Promise<Json>((resolve, reject) => {
      const id = this.nextRequestId++;
      const cleanupTimeout = (): void => {
        if (!this.pending.delete(id)) return;
        this.timedOutIds.add(id);
        while (this.timedOutIds.size > 1024) {
          const oldest = this.timedOutIds.values().next().value;
          if (oldest === undefined) break;
          this.timedOutIds.delete(oldest);
        }
        this.health.requestsChanged();
      };
      try {
        this.pending.set(id, { cls, resolve, reject, ...(sync ? { sync } : {}) });
        limit?.ended?.catch(cleanupTimeout);
        this.send(params === undefined ? { id, method } : { id, method, params }, sent);
        this.health.requestsChanged();
      } catch (e) {
        this.pending.delete(id);
        reject(e);
      }
    });
  }

  protected emit(e: ClientEvent): void {
    isolated(this.listeners, e);
  }
  on(listener: (e: ClientEvent) => void): () => void {
    this.listeners.add(listener);
    return () => void this.listeners.delete(listener);
  }

  /** `category` and `detail` are what the host's log gets: fixed names, kinds and numbers, never `what`, which may carry feed ids or
   *  exception text. */
  protected violation(
    code: number,
    what: string,
    category = what,
    detail?: Record<string, string | number | boolean>
  ): void {
    this.emit({ type: 'protocolViolation', what });
    this.diag('link-violation', { linkSeq: this.connSeq, code, category, ...detail });
    this.dropLink(code, what);
  }

  /** A frame of `f`'s feed that does not continue the position received: which kind of feed and notification, and the positions. */
  protected feedGap(n: JsonRpcNotification, f: FeedStamp, feedKind: 'app' | 'thread' | 'control' | 'scoped'): void {
    const cur = this.recv.get(f.id);
    this.violation(1002, `feed gap on ${f.id}`, 'feed gap', {
      feedKind,
      // A method the table does not list is the peer's text: logged as `unknown`.
      method: isKnownNotification(n.method) ? n.method : 'unknown',
      hadPosition: cur !== undefined,
      ...(cur ? { epochChanged: cur.epoch !== f.epoch, expectedSeq: cur.seq + 1 } : {}),
      receivedSeq: firstOf(f),
      ...(f.from !== undefined ? { receivedThroughSeq: f.seq } : {}),
    });
  }

  /** Whether `f` (not a snapshot) is the next frame of its feed's repeated range (`repeated`): it is dropped and the range advances. */
  protected repeats(f: FeedStamp, n: JsonRpcNotification): boolean {
    const range = this.repeated.get(f.id);
    if (!range) return false;
    const cur = this.recv.get(f.id);
    if (cur?.epoch === f.epoch && f.from === undefined && f.seq === range.next - 1 && standsAtFeed(n)) return true;
    if (cur?.epoch === f.epoch && firstOf(f) === range.next && f.seq <= range.through) {
      range.next = f.seq + 1;
      if (range.next > range.through) this.repeated.delete(f.id);
      return true;
    }
    this.repeated.delete(f.id);
    return false;
  }

  /** Ends this connection from this side and goes on to the ladder. A transport that closes the socket when asked need not report
   *  it back (a window's port does not), so the end is taken here; the transport's own report, if one comes, is of the old
   *  connection and is ignored. */
  protected dropLink(code: number, reason: string): void {
    const w = this.writer;
    if (!w) return;
    this.connSeq++;
    w.close(code, reason);
    this.onClosed();
  }

  /** The question the core answers at once: any answer, an error included, is progress from it. */
  protected probe(sent: SentClaim): void {
    this.probesOut++;
    this.rpc('thread/unsubscribe', { threadId: 'link-check' } as unknown as Json, 'C0', undefined, sent)
      .catch(() => {})
      .finally(() => this.probesOut--);
  }

  protected readonly health: LinkHealth;

  /** Whether the core is alive: a fresh probe and observation window begin now, and the answer is the health machine's verdict,
   *  which drops the link when the window passes with no progress from the core (a link that died unseen, as after a machine's
   *  sleep). Whatever state an earlier cycle held is void. False when there was no ready connection. */
  checkLink(): Promise<boolean> {
    return this.health.check();
  }

  /** A frame from the transport. It is handled at once while the turn's budget lasts; after that it waits, in arrival order, for
   *  a later turn, as a fold does: a socket read that delivers many frames cannot hold the thread for all of them. */
  protected arrive(conn: number, text: string): void {
    this.health.progress();
    // The frame that opens a turn is its first unit, which every turn runs whatever the budget.
    const opens = this.turnOpen === 0;
    this.openTurn();
    if (this.inbox.length === 0 && (opens || this.now() - this.turnStart <= this.budgetMs)) {
      this.onFrame(text);
      return;
    }
    this.inbox.push({ conn, text });
    if (!this.draining) void this.drainInbox();
  }

  protected async drainInbox(): Promise<void> {
    this.draining = true;
    const pace = this.pace();
    let loop = true;
    try {
      while (this.inbox.length > 0) {
        if (loop) {
          try {
            for (let wait = pace(); wait; wait = pace()) await wait;
          } catch {
            // No turn can be had: what arrived is handled now rather than never.
            loop = false;
          }
        }
        const next = this.inbox.shift();
        if (!next) break;
        if (next.conn !== this.connSeq) continue;
        if (next.text === null) this.onClosed();
        else this.onFrame(next.text);
      }
    } finally {
      this.draining = false;
    }
  }

  protected onFrame(text: string): void {
    // RFC 6455: 1007 for a payload that does not decode, 1002 for a sequence violation.
    let m: Record<string, unknown>;
    try {
      m = JSON.parse(text) as Record<string, unknown>;
    } catch {
      this.violation(1007, 'invalid json');
      return;
    }
    if (typeof m !== 'object' || m === null || Array.isArray(m)) {
      this.violation(1007, 'frame is not an object');
      return;
    }
    if (typeof m.method === 'string') {
      if ('id' in m) {
        this.onServerRequest({
          id: m.id as RequestId,
          method: m.method,
          params: m.params ?? null,
        } as ServerRequest);
        return;
      }
      if (!validFeed(m.feed)) {
        this.violation(1007, 'bad notification');
        return;
      }
      this.onNotification(m as unknown as JsonRpcNotification);
      return;
    }
    const p = this.pending.get(m.id as RequestId);
    if (!p) {
      // A response arriving after a caller timed out was pruned cleanly from pending.
      if (this.timedOutIds.delete(m.id as RequestId)) return;
      this.violation(1002, 'response to unknown request');
      return;
    }
    if ('error' in m && !validErrorBody(m.error)) {
      // stays pending: the close settles it
      this.violation(1007, 'bad error body');
      return;
    }
    this.pending.delete(m.id as RequestId);
    this.health.requestsChanged();
    if ('error' in m) {
      const err = m.error as JsonRpcErrorBody;
      if (err.code !== -32001) this.countResponse(p.cls);
      p.reject(rpcFailure(err));
      return;
    }
    this.countResponse(p.cls);
    try {
      p.sync?.(m.result as Json);
    } catch (e) {
      p.reject(e as ClientFailure);
      return;
    }
    p.resolve(m.result as Json);
  }

  protected countResponse(cls: RequestClass | undefined): void {
    this.responses++;
    if (cls) this.classResponses[cls]++;
    this.pulse();
  }

  protected pulse(): void {
    for (const w of this.wake.splice(0)) w();
  }
  protected async waitUntil(done: () => boolean, ended?: Promise<never>): Promise<void> {
    let over = false;
    ended?.catch(() => {
      over = true;
      this.pulse();
    });
    while (!done() && !over && this.writer !== null && !this.terminal)
      await new Promise<void>((r) => this.wake.push(r));
  }

  protected onServerRequest(r: ServerRequest): void {
    // Only what the core offers every eligible connection, and resolves itself, is held; a capability holder's request is its
    // handler's to end, and a method the table does not list is not held (`isOfferedRequest`).
    if (isOfferedRequest(r.method)) {
      this.serverRequests.set(jsonKey(r.id), r);
      this.book?.offered(r);
      this.touchSurface(r);
    }
    this.emit({ type: 'serverRequest', request: r });
  }
  pendingServerRequests(): readonly ServerRequest[] {
    return [...this.serverRequests.values()];
  }
  feedPosition(feedId: string): StreamPosition | undefined {
    const position = this.recv.get(feedId);
    return position ? { epoch: position.epoch, seq: position.seq, order: position.order } : undefined;
  }
  respond(id: RequestId, answer: ServerRequestAnswer): void {
    this.send({ id, ...answer });
  }
  notify(method: string, params: Json): void {
    this.send({ method, params });
  }
  sendBinary(data: Uint8Array): void {
    const w = this.writer;
    if (!w) throw fail({ kind: 'connectionLost' });
    if (!w.sendBinary) throw fail({ kind: 'protocolViolation', what: 'transport has no binary lane' });
    if (data.byteLength > this.server.limits.maxMediaFrameBytes + 16)
      throw fail({ kind: 'protocolViolation', what: 'media frame over maxMediaFrameBytes' });
    w.sendBinary(data);
  }

  // ── calls ──

  protected callSyncHook(method: string, params: Json): ((v: Json) => void) | undefined {
    if (startsControlThread(method, params)) return (v) => void this.holdStarted(v, true);
    if (method === 'thread/approval/answer') return (v) => this.answerAccepted(params, v);
    const feedId = (params as { feedId?: string } | null)?.feedId;
    if (!feedId) return undefined;
    if (method === 'feed/subscribe') return (v) => this.attached(feedId, v);
    if (method === 'feed/unsubscribe') {
      return () => {
        this.recv.delete(feedId);
        this.feedChains.delete(feedId);
        if (!this.requestsFor.has(feedId)) this.threadLastEvent.delete(feedId);
        this.repeated.delete(feedId);
        this.awaitingSnapshot.delete(feedId);
        this.dropToken(feedId);
        this.subId.delete(feedId);
      };
    }
    return undefined;
  }

  call(method: string, params: unknown, options?: CallOptions): Promise<never> {
    const info = methodInfo(method);
    if (!info) return Promise.reject(fail({ kind: 'unknownMethod', method }));
    let p = params as Json;
    if (info.mutation) {
      const given = (p as { opId?: string } | null)?.opId;
      p = {
        ...(p as object),
        opId: options?.opId ?? given ?? (this.o.newOpId ?? (() => uuidv7(Date.now())))(),
      } as Json;
    }
    const opId = info.mutation ? (p as { opId: string }).opId : null;
    const sync = this.callSyncHook(method, p);
    return this.bounded(method, options?.timeoutMs, opId, (limit) =>
      this.run(method, p, info, sync, false, options?.sent, limit)
    ) as Promise<never>;
  }

  protected bounded<T>(
    method: string,
    timeoutMs: number | undefined,
    opId: string | null,
    start: (limit: CallLimit, abandoned: Promise<ClientErrorDetail>) => Promise<T>,
    signal?: AbortSignal,
    /** The request this wait is for, when it is not the caller's own (a shared attach): whether it is out is read there. */
    of?: CallLimit
  ): Promise<T> {
    let quit!: (error: ClientFailure) => void;
    const ended = new Promise<never>((_, reject) => (quit = reject));
    ended.catch(() => undefined);
    const limit: CallLimit = { method, expired: false, sent: false, ended };
    const out = (): boolean => (of ?? limit).sent;
    const explicit = timeoutMs !== undefined;
    const ms = timeoutMs ?? this.o.requestTimeoutMs ?? DEFAULT_REQUEST_TIMEOUT_MS;
    let abandon!: (cause: ClientErrorDetail) => void;
    // Resolves when the caller stops waiting (its bound, or its signal), so work owed to that wait can end with it.
    const abandoned = new Promise<ClientErrorDetail>((resolve) => (abandon = resolve));
    return new Promise<T>((resolve, reject) => {
      const end = (): void => {
        if (limit.expired) return;
        limit.expired = true;
        const cause: ClientErrorDetail = { kind: 'requestTimeout', method, sent: out() };
        abandon(cause);
        quit(fail(cause));
        reject(fail(opId !== null && out() ? { kind: 'opOutcomeUnknown', opId, state: 'statusFailed', cause } : cause));
      };
      const timer = setTimeout(() => {
        if (out() && !explicit) return;
        end();
      }, ms);
      const settle = (): void => {
        clearTimeout(timer);
        signal?.removeEventListener('abort', end);
      };
      signal?.addEventListener('abort', end, { once: true });
      if (signal?.aborted) end();
      start(limit, abandoned).then(
        (value) => {
          settle();
          resolve(value);
        },
        (error) => {
          settle();
          reject(error);
        }
      );
    });
  }

  /** The one way a control thread becomes held, whichever way its start was confirmed. `subscribed`: the reply itself subscribed this
   *  connection (the direct answer); otherwise (`op/status` confirmed a start made on a connection that is gone) it is resumed here,
   *  and the caller has the thread only once that is answered. Ended by `releaseHeld`. */
  protected holdStarted(reply: Json, subscribed: boolean): Promise<Json> {
    const id = (reply as { thread?: { id?: unknown } } | null)?.thread?.id;
    if (typeof id !== 'string') return Promise.resolve(reply);
    const window: ResumeWindow = { none: true };
    this.held.set(id, window);
    if (subscribed) this.attached(id, reply);
    return subscribed ? Promise.resolve(reply) : this.restoreHeld(id, window).then(() => reply);
  }

  /** The one way a hold ends (unsubscribed, or the client closed; an unrestorable thread ends in `restoreHeld` the same way): what
   *  waits on the thread's resume is let go. */
  protected releaseHeld(threadId: string): void {
    this.held.delete(threadId);
    this.heldRestoring.get(threadId)?.end();
    this.heldRestoring.delete(threadId);
  }
  /** `stay` calls (stub resolution inside the fold) never wait for a reconnect: they reject `connectionLost` instead. */
  protected run(
    method: string,
    params: Json,
    info: MethodInfo,
    sync?: (v: Json) => void,
    stay = false,
    onSent?: SentClaim,
    limit?: CallLimit
  ): Promise<Json> {
    const named = (params as { threadId?: unknown } | null)?.threadId;
    if (typeof named !== 'string') return this.runRequest(method, params, info, sync, stay, onSent, limit);
    this.requestsFor.set(named, (this.requestsFor.get(named) ?? 0) + 1);
    return this.runRequest(method, params, info, sync, stay, onSent, limit).finally(() => {
      const left = (this.requestsFor.get(named) ?? 1) - 1;
      if (left > 0) return this.requestsFor.set(named, left);
      this.requestsFor.delete(named);
      if (!this.subs.has(named) && !this.held.has(named)) this.threadLastEvent.delete(named);
    });
  }
  protected async runRequest(
    method: string,
    params: Json,
    info: MethodInfo,
    sync?: (v: Json) => void,
    stay = false,
    onSent?: SentClaim,
    limit?: CallLimit
  ): Promise<Json> {
    const generation = this.generation;
    // Work that ended leaves the wait it is in at once; it is never written after that.
    const unlessEnded = <T>(wait: Promise<T>): Promise<T> => (limit?.ended ? Promise.race([wait, limit.ended]) : wait);
    for (;;) {
      if (stay) {
        if (this.status.state !== 'ready' || generation !== this.generation) throw fail({ kind: 'connectionLost' });
      } else {
        await unlessEnded(this.whenReady(limit?.ended));
        // A request naming a held control thread leaves only once that thread is subscribed again on this connection. A resume the
        // core refused (the thread is gone) never lets the request go on naming it: it fails here, nothing sent.
        const naming = (params as { threadId?: unknown } | null)?.threadId;
        const restoring =
          typeof naming === 'string' && method !== 'thread/resume' ? this.heldRestoring.get(naming) : undefined;
        if (restoring) {
          const lost = await unlessEnded(restoring.done);
          if (lost) throw fail(lost);
          continue;
        }
      }
      // The caller was told it failed: a request that never left does not leave now.
      if (limit?.expired) throw fail({ kind: 'requestTimeout', method, sent: false });
      const sentGeneration = this.generation;
      const sent: SentAt = { all: this.responses, byClass: { ...this.classResponses }, feed: this.feedEvents };
      try {
        if (limit) limit.sent = true;
        return await this.rpc(method, params, info.class, sync, onSent, limit);
      } catch (e) {
        const d = detailOf(e);
        if (d.kind === 'rpc' && d.code === -32001) {
          // Refused before it ran: it has not been out.
          if (limit) limit.sent = false;
          await unlessEnded(this.awaitRetryTrigger(d, sent, limit?.ended));
          if (sentGeneration !== this.generation && (method === 'feed/subscribe' || method === 'feed/unsubscribe')) {
            throw fail({ kind: 'connectionLost' });
          }
          continue;
        }
        if (d.kind === 'connectionLost' && info.mutation) return this.ops.awaitReconcile(method, params, info);
        throw e;
      }
    }
  }

  protected whenReady(ended?: Promise<never>): Promise<void> {
    if (this.status.state === 'ready') return Promise.resolve();
    if (this.terminal) return Promise.reject(fail(this.terminal));
    return new Promise((ok, err) => {
      const waiter = { ok, err };
      this.readyWaiters.push(waiter);
      // A request that ended no longer waits for the link: its waiter goes with it.
      ended?.catch(() => {
        const at = this.readyWaiters.indexOf(waiter);
        if (at >= 0) this.readyWaiters.splice(at, 1);
      });
    });
  }

  /** SPEC R7: every trigger is a fact that arrives while the scope progresses; none is a timer. */
  protected async awaitRetryTrigger(
    d: Extract<ClientErrorDetail, { kind: 'rpc' }>,
    sent: SentAt,
    ended?: Promise<never>
  ): Promise<void> {
    const data = d.data;
    switch (data?.reason) {
      case 'inflightLimit': {
        const cls = data.class;
        return this.waitUntil(() => this.classResponses[cls] > sent.byClass[cls], ended);
      }
      case 'queueFull':
        return this.waitUntil(() => this.responses > sent.all, ended);
      case 'windowFull': {
        const t = data.threadId;
        return this.waitUntil(() => (this.threadLastEvent.get(t) ?? 0) > sent.feed, ended);
      }
      default:
        throw fail(d);
    }
  }

  readBlob(ref: BlobRef, options?: Pick<CallOptions, 'sent'>): Promise<Uint8Array> {
    return this.blobs.readBlob(ref, options);
  }

  readBlobProgressive(ref: BlobRef, options?: ProgressiveReadOptions): Promise<Uint8Array> {
    return this.blobs.readBlobProgressive(ref, options);
  }

  readBlobRange(ref: BlobRef, range: BlobRange, options?: ProgressiveReadOptions): Promise<Uint8Array> {
    return this.blobs.readBlobRange(ref, range, options);
  }

  protected clearReplaySections(): void {
    // Overridden by Engine to clear coalesced replay section updates.
  }

  putBlob(bytes: Uint8Array, mediaType: string, options?: PutBlobOptions): Promise<BlobRef> {
    return this.blobs.putBlob(bytes, mediaType, options);
  }
}

export { EngineBase };
