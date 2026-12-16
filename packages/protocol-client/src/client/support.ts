// Shared protocol client primitives: feed guards, windows, attach shape, scheduling and listener delivery.
import type {
  ClientErrorDetail,
  FeedStamp,
  Json,
  JsonRpcNotification,
  MethodInfo,
  RequestClass,
  RequestId,
  ResumeWindow,
  ServerRequest,
  ThreadResumeResponse,
} from '../api.ts';
import { isObj } from '../obj.ts';

/** The refusals of a restore that mean the feed itself is gone (a retry cannot change them). */
const FEED_GONE: ReadonlySet<string> = new Set([
  'threadNotFound',
  'storeDamaged',
  'permissionDenied',
  'capabilityUnavailable',
  'methodNotFound',
  'invalidParams',
]);
/** What one call's time limit knows of the call (`Engine.bounded`). */
interface CallLimit {
  readonly method: string;
  /** The limit passed and the caller was told. */
  expired: boolean;
  /** Its request is out (written, not refused). */
  sent: boolean;
  /** Rejects when the work the request belongs to ended: `run` then leaves whatever it waits in (readiness, backpressure). */
  readonly ended?: Promise<never>;
}
/** A `thread/start` of a control thread: the client keeps the subscription its reply gave. */
const startsControlThread = (method: string, params: unknown): boolean =>
  method === 'thread/start' && (params as { kind?: unknown } | null)?.kind === 'control';
interface SentAt {
  readonly all: number;
  readonly byClass: Record<RequestClass, number>;
  readonly feed: number;
}

const INTERNAL: MethodInfo = { class: 'C0', mutation: false, opScope: () => undefined };
const READ_C1: MethodInfo = { class: 'C1', mutation: false, opScope: () => undefined };
const classes = (): Record<RequestClass, number> => ({ C0: 0, C1: 0, C2: 0, C3: 0 });
const jsonKey = (id: RequestId): string => JSON.stringify(id);
/** The thread whose approval card a server request is: the top-level chat that shows a sub-agent's, else the asking thread. */
const surfaceOf = (r: ServerRequest): string => {
  const p = r.params as { threadId: string; surfaceThreadId?: string };
  return p.surfaceThreadId ?? p.threadId;
};
/** Whether a resume in `held` shows everything one in `asked` would. */
const windowCovers = (held: ResumeWindow, asked: ResumeWindow): boolean => {
  if ('none' in asked) return true;
  if ('lastItems' in held && 'lastItems' in asked) return held.lastItems >= asked.lastItems;
  if ('lastTurns' in held && 'lastTurns' in asked) return held.lastTurns >= asked.lastTurns;
  return false;
};
const retainWindow = (asked: ResumeWindow, held: ResumeWindow | undefined): ResumeWindow =>
  held && windowCovers(held, asked) ? held : asked;
/** The one attach of a thread: its `thread/resume` from the moment it is queued to its answer, and the snapshot request a
 *  legacy replay needs after it. It belongs to the thread, not to a caller or a window. */
interface Attach {
  readonly window: ResumeWindow;
  readonly sent: Promise<void>;
  /** How it ends, for everyone who waits on it; no waiter's own bound is part of it. */
  readonly outcome: Promise<ThreadResumeResponse>;
  /** What `run` holds of it: an attach that ended is not written, or written again. */
  readonly limit: CallLimit;
  token?: number;
  /** Its answer promised a snapshot that is not folded yet: receiving the snapshot is not having it. */
  owes: boolean;
  /** It has its outcome. One that succeeded stays listed while its snapshot is owed. */
  done: boolean;
  /** Ended without an answer (`end`): its answer, when it comes, changes nothing. */
  ended: boolean;
  /** The callers waiting on it now. */
  waiters: number;
  /** The caller that started it stopped waiting. */
  ownerLeft(cause: ClientErrorDetail): void;
  /** Ends it with `detail` for every waiter: the thread's loss, or nobody left waiting for a request not written yet. */
  end(detail: ClientErrorDetail): void;
}
const validFeed = (f: unknown): boolean =>
  f === undefined ||
  (isObj(f) &&
    typeof f.id === 'string' &&
    typeof f.epoch === 'string' &&
    typeof f.seq === 'number' &&
    (f.from === undefined || (typeof f.from === 'number' && f.from <= f.seq)));
/** The first position a frame stands for: a coalesced frame (`feed.from`, announced with `feedRanges`) covers `from..=seq`. */
const firstOf = (f: FeedStamp): number => f.from ?? f.seq;
/** A frame of a positioned subscription stamped with the feed position it stands at (`thread/window/changed`, and
 *  `thread/transcript/changed` that carries a unit), which it does not advance. */
const standsAtFeed = (n: JsonRpcNotification): boolean =>
  n.method === 'thread/window/changed' ||
  (n.method === 'thread/transcript/changed' && isObj(n.params) && n.params.change !== undefined);

const SMALL_POSITIONED_SNAPSHOT_UNITS = 128;
const noPace: Pace = () => undefined;

/** Whether `params` is a small positioned `thread/snapshot` that can fold synchronously in one pass. */
function isSmallPositionedSnapshot(params: Json): boolean {
  if (!isObj(params) || !isObj(params.window)) return false;
  const loose = Array.isArray(params.items) ? params.items.length : 0;
  if (loose > SMALL_POSITIONED_SNAPSHOT_UNITS) return false;
  const added = params.window.added;
  if (!Array.isArray(added)) return true;
  let units = loose;
  for (const entry of added) {
    if (!isObj(entry) || !Array.isArray(entry.units)) continue;
    units += entry.units.length;
    if (units > SMALL_POSITIONED_SNAPSHOT_UNITS) return false;
  }
  return true;
}
const validErrorBody = (e: unknown): boolean => isObj(e) && typeof e.code === 'number' && typeof e.message === 'string';
/** Delivers `value` to every listener: one that throws is reported and the others still hear it (a listener owns its failure). */
function isolated<T>(listeners: ReadonlySet<(value: T) => void>, value: T): void {
  for (const listener of [...listeners]) {
    try {
      listener(value);
    } catch (error) {
      console.error('A listener of the core connection threw:', error);
    }
  }
}
function drain<V>(m: Map<unknown, V>): V[] {
  const all = [...m.values()];
  m.clear();
  return all;
}

/** The page's own macrotask queue: a message port's task runs in the next loop turn in a hidden page too, where a timer
 *  waits a second or more and what the core sends meanwhile would be held unfolded. */
let turnPort: { post(callback: () => void): void } | undefined;
function pageMacrotask(callback: () => void): void {
  if (!turnPort) {
    const waiting: Array<() => void> = [];
    // The DOM's and Node's ports share these members; the types in scope name only one of the two.
    const channel = new MessageChannel() as unknown as {
      port1: { onmessage: (() => void) | null; unref?: () => void };
      port2: { postMessage(value: unknown): void };
    };
    channel.port1.onmessage = () => waiting.shift()?.();
    // Under Node (no setImmediate only when a test removes it) an open port would hold the process.
    channel.port1.unref?.();
    turnPort = {
      post(next) {
        waiting.push(next);
        channel.port2.postMessage(0);
      },
    };
  }
  turnPort.post(callback);
}

function nextMacrotask(callback: () => void): void {
  // Read at call time: the renderer's program has no Node globals, and a page has no setImmediate.
  const immediate = (globalThis as { setImmediate?: (callback: () => void) => unknown }).setImmediate;
  if (typeof immediate === 'function') immediate(callback);
  else if (typeof MessageChannel === 'function') pageMacrotask(callback);
  else setTimeout(callback, 0);
}

/** A fold waiting for the next loop turn. */
interface Waiter {
  resume: () => void;
  fail: (error: unknown) => void;
}

/** A fold's pace (`Engine.pace`): nothing when its next unit may run now, else the wait for the next loop turn. */
type Pace = () => Promise<void> | undefined;

export type { Attach, CallLimit, Pace, SentAt, Waiter };
export {
  FEED_GONE,
  INTERNAL,
  READ_C1,
  classes,
  drain,
  firstOf,
  isSmallPositionedSnapshot,
  isolated,
  jsonKey,
  nextMacrotask,
  noPace,
  retainWindow,
  startsControlThread,
  standsAtFeed,
  surfaceOf,
  validErrorBody,
  validFeed,
  windowCovers,
};
