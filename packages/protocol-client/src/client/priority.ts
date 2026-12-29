// Outbound control-frame prioritization and timed-out queue pruning.
// High-priority interactive control frames (approvals, Stop/interrupt, typing/input)
// preempt bulk file/blob transfers, and timed-out queued entries are cleared cleanly.

export type ControlPriority = 'high' | 'normal' | 'bulk';

const HIGH_PRIORITY_METHODS = new Set([
  'thread/approval/answer',
  'turn/interrupt',
  'turn/steer',
  'turn/start',
  'thread/cancel',
  'thread/stop',
  'thread/input',
  'terminal/input',
  'browser/input',
  'screen/input',
]);

const BULK_METHODS = new Set(['blob/put', 'blob/read', 'blob/putBegin', 'blob/putChunk', 'blob/putFinish']);

/** Classify a JSON-RPC method (or response to a server approval/input request) into its dispatch priority. */
export function classifyControlPriority(method: string | undefined, isServerRequestResponse = false): ControlPriority {
  if (isServerRequestResponse) return 'high';
  if (!method) return 'normal';
  if (HIGH_PRIORITY_METHODS.has(method)) return 'high';
  if (BULK_METHODS.has(method)) return 'bulk';
  return 'normal';
}

export interface QueuedControlItem<T> {
  readonly id: string | number;
  readonly priority: ControlPriority;
  readonly deadlineMs?: number;
  readonly payload: T;
  readonly onCancel?: (reason: 'timeout' | 'cleared') => void;
}

export const DEFAULT_PRIORITY_QUEUE_MAX_SIZE = 512;

/** Three-lane FIFO priority queue with clean timeout pruning and bounded capacity. */
export class PriorityOutboundQueue<T> {
  private readonly high: Array<QueuedControlItem<T>> = [];
  private readonly normal: Array<QueuedControlItem<T>> = [];
  private readonly bulk: Array<QueuedControlItem<T>> = [];
  private readonly maxSize: number;

  constructor(maxSize = DEFAULT_PRIORITY_QUEUE_MAX_SIZE) {
    this.maxSize = Math.max(1, maxSize);
  }

  enqueue(item: QueuedControlItem<T>, nowMs = Date.now()): void {
    if (this.size >= this.maxSize) {
      this.pruneExpired(nowMs);
    }
    if (this.size >= this.maxSize) {
      throw new Error(`PriorityOutboundQueue capacity (${this.maxSize}) exceeded.`);
    }
    this.lane(item.priority).push(item);
  }

  get size(): number {
    return this.high.length + this.normal.length + this.bulk.length;
  }

  /** Dequeue the next non-expired item in priority order (high -> normal -> bulk). */
  dequeue(nowMs = Date.now()): QueuedControlItem<T> | undefined {
    this.pruneExpired(nowMs);
    return this.high.shift() ?? this.normal.shift() ?? this.bulk.shift();
  }

  /** Remove a specific queued entry by id (e.g. when its caller timed out or aborted). */
  cancel(id: string | number, reason: 'timeout' | 'cleared' = 'timeout'): boolean {
    for (const lane of [this.high, this.normal, this.bulk]) {
      const idx = lane.findIndex((entry) => entry.id === id);
      if (idx >= 0) {
        const [removed] = lane.splice(idx, 1);
        removed?.onCancel?.(reason);
        return true;
      }
    }
    return false;
  }

  /** Drop every entry whose deadline has passed and notify its cancellation hook. */
  pruneExpired(nowMs = Date.now()): number {
    let pruned = 0;
    for (const lane of [this.high, this.normal, this.bulk]) {
      let write = 0;
      for (let read = 0; read < lane.length; read++) {
        const entry = lane[read];
        if (!entry) continue;
        if (entry.deadlineMs !== undefined && nowMs >= entry.deadlineMs) {
          entry.onCancel?.('timeout');
          pruned += 1;
        } else {
          lane[write++] = entry;
        }
      }
      lane.length = write;
    }
    return pruned;
  }

  clear(): void {
    for (const lane of [this.high, this.normal, this.bulk]) {
      for (const entry of lane.splice(0)) entry.onCancel?.('cleared');
    }
  }

  private lane(priority: ControlPriority): Array<QueuedControlItem<T>> {
    if (priority === 'high') return this.high;
    if (priority === 'bulk') return this.bulk;
    return this.normal;
  }
}
