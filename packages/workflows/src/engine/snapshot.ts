import { assertSafePropertyKey, createSafeRecord, sanitizeValue, WorkflowError, type WorkflowIR } from '../ir.ts';
import {
  MAX_DURATION_MS,
  MAX_HISTORY_ENTRIES,
  MAX_SNAPSHOT_BYTES,
  MAX_SNAPSHOT_INSTANCES,
  MAX_STATES,
  MAX_STEP_LOOPS,
  utf8ByteLength,
} from '../limits.ts';
import { isPlainObject, validateSubjectKey, validateTimestamp } from './helpers.ts';
import type { MutableInstance, TransitionRecord, WorkflowEngineSnapshot, WorkflowInstanceSnapshot } from './types.ts';

const VALID_STATUSES: ReadonlySet<string> = new Set([
  'running',
  'waiting_event',
  'waiting_delay',
  'completed',
  'failed',
  'cancelled',
]);

function validateSnapshotHistory(history: unknown): TransitionRecord[] {
  if (!Array.isArray(history) || history.length > MAX_HISTORY_ENTRIES) {
    throw new WorkflowError('SNAPSHOT_ERROR', 'Snapshot history is invalid or exceeds MAX_HISTORY_ENTRIES');
  }
  const cleanHistory: TransitionRecord[] = [];
  for (let j = 0; j < history.length; j += 1) {
    const entry = history[j] as unknown;
    if (!isPlainObject(entry)) {
      throw new WorkflowError('SNAPSHOT_ERROR', `Invalid history entry at index ${j}`);
    }
    if (typeof entry.from !== 'string' || typeof entry.to !== 'string' || typeof entry.atMs !== 'number') {
      throw new WorkflowError('SNAPSHOT_ERROR', `Malformed history entry at index ${j}`);
    }
    validateTimestamp(entry.atMs);
    if (entry.event !== undefined && typeof entry.event !== 'string') {
      throw new WorkflowError('SNAPSHOT_ERROR', `Malformed history event at index ${j}`);
    }
    cleanHistory.push(
      entry.event !== undefined
        ? { from: entry.from, to: entry.to, atMs: entry.atMs, event: entry.event }
        : { from: entry.from, to: entry.to, atMs: entry.atMs }
    );
  }
  return cleanHistory;
}

function validateSnapshotLoopCounts(snap: WorkflowInstanceSnapshot, ir: WorkflowIR): Record<string, number> {
  if (!isPlainObject(snap.loopCounts)) {
    throw new WorkflowError('SNAPSHOT_ERROR', `Snapshot loopCounts must be an object for "${snap.subjectKey}"`);
  }
  const loopKeys = Object.getOwnPropertyNames(snap.loopCounts);
  if (loopKeys.length > MAX_STATES) {
    throw new WorkflowError(
      'LIMIT_EXCEEDED',
      `Snapshot loopCounts key count (${loopKeys.length}) exceeds MAX_STATES (${MAX_STATES})`
    );
  }
  const cleanLoops = createSafeRecord<number>();
  for (const stateId of loopKeys) {
    assertSafePropertyKey(stateId, 'snapshot.loopCounts');
    if (!Object.hasOwn(snap.loopCounts, stateId)) continue;
    if (!Object.hasOwn(ir.states, stateId)) {
      throw new WorkflowError(
        'SNAPSHOT_ERROR',
        `Snapshot loopCounts references unknown state "${stateId}" in workflow "${snap.workflowId}"`
      );
    }
    const count = snap.loopCounts[stateId];
    if (typeof count !== 'number' || !Number.isInteger(count) || count < 0 || count > MAX_STEP_LOOPS) {
      throw new WorkflowError('SNAPSHOT_ERROR', `Invalid loopCount for state "${stateId}"`);
    }
    cleanLoops[stateId] = count;
  }
  return cleanLoops;
}

export function restoreInstanceFromSnapshot(
  rawSnap: unknown,
  index: number,
  workflows: ReadonlyMap<string, WorkflowIR>,
  seenSubjects: ReadonlySet<string>
): MutableInstance {
  if (!isPlainObject(rawSnap)) {
    throw new WorkflowError('SNAPSHOT_ERROR', `Snapshot instance at index ${index} must be an object`);
  }
  const snap = rawSnap as unknown as WorkflowInstanceSnapshot;
  if (snap.workflowVersion !== 1) {
    throw new WorkflowError(
      'SNAPSHOT_ERROR',
      `Unsupported snapshot workflowVersion "${String(snap.workflowVersion)}" at index ${index}`
    );
  }
  validateSubjectKey(snap.subjectKey);
  if (seenSubjects.has(snap.subjectKey)) {
    throw new WorkflowError('SNAPSHOT_ERROR', `Duplicate subjectKey "${snap.subjectKey}" in snapshot`);
  }
  if (typeof snap.workflowId !== 'string') {
    throw new WorkflowError('SNAPSHOT_ERROR', `Malformed workflowId at index ${index}`);
  }
  const ir = workflows.get(snap.workflowId);
  if (!ir) {
    throw new WorkflowError('SNAPSHOT_ERROR', `Snapshot references unregistered workflow "${snap.workflowId}"`);
  }
  if (typeof snap.currentState !== 'string' || !Object.hasOwn(ir.states, snap.currentState)) {
    throw new WorkflowError(
      'SNAPSHOT_ERROR',
      `Snapshot state "${String(snap.currentState)}" does not exist in workflow "${snap.workflowId}"`
    );
  }
  validateTimestamp(snap.createdAtMs);
  validateTimestamp(snap.updatedAtMs);
  if (snap.updatedAtMs < snap.createdAtMs) {
    throw new WorkflowError('SNAPSHOT_ERROR', `Snapshot updatedAtMs precedes createdAtMs for "${snap.subjectKey}"`);
  }
  if (snap.wakeAtMs !== null) {
    if (typeof snap.wakeAtMs !== 'number') {
      throw new WorkflowError('SNAPSHOT_ERROR', `Snapshot wakeAtMs must be a number or null for "${snap.subjectKey}"`);
    }
    validateTimestamp(snap.wakeAtMs);
    if (snap.wakeAtMs - snap.updatedAtMs > MAX_DURATION_MS) {
      throw new WorkflowError('LIMIT_EXCEEDED', `Snapshot wakeAtMs delta exceeds MAX_DURATION_MS (${MAX_DURATION_MS})`);
    }
  }
  if (snap.waitingForEvent !== null && typeof snap.waitingForEvent !== 'string') {
    throw new WorkflowError(
      'SNAPSHOT_ERROR',
      `Snapshot waitingForEvent must be a string or null for "${snap.subjectKey}"`
    );
  }
  if (snap.error !== null && typeof snap.error !== 'string') {
    throw new WorkflowError('SNAPSHOT_ERROR', `Snapshot error must be a string or null for "${snap.subjectKey}"`);
  }
  if (typeof snap.status !== 'string' || !VALID_STATUSES.has(snap.status)) {
    throw new WorkflowError('SNAPSHOT_ERROR', `Invalid instance status "${String(snap.status)}"`);
  }

  const currentNode = ir.states[snap.currentState];
  if (snap.status === 'waiting_delay' && (currentNode.kind !== 'delay' || snap.wakeAtMs === null)) {
    throw new WorkflowError(
      'SNAPSHOT_ERROR',
      `Snapshot waiting_delay requires a delay state with non-null wakeAtMs for "${snap.subjectKey}"`
    );
  }
  if (
    snap.status === 'waiting_event' &&
    (currentNode.kind !== 'wait_event' || snap.waitingForEvent !== currentNode.event)
  ) {
    throw new WorkflowError(
      'SNAPSHOT_ERROR',
      `Snapshot waiting_event does not match wait_event state "${snap.currentState}" for "${snap.subjectKey}"`
    );
  }
  if (snap.status === 'completed' && (currentNode.kind !== 'terminal' || currentNode.outcome !== 'completed')) {
    throw new WorkflowError(
      'SNAPSHOT_ERROR',
      `Snapshot completed status requires a completed terminal state for "${snap.subjectKey}"`
    );
  }

  if (!isPlainObject(snap.context)) {
    throw new WorkflowError('SNAPSHOT_ERROR', `Snapshot context must be an object for "${snap.subjectKey}"`);
  }
  const cleanContext = sanitizeValue(snap.context, 'snapshot.context') as Record<string, unknown>;
  const cleanLoops = validateSnapshotLoopCounts(snap, ir);
  const cleanHistory = validateSnapshotHistory(snap.history);

  return {
    subjectKey: snap.subjectKey,
    workflowId: snap.workflowId,
    workflowVersion: 1,
    currentState: snap.currentState,
    status: snap.status,
    context: cleanContext,
    loopCounts: cleanLoops,
    wakeAtMs: snap.wakeAtMs,
    waitingForEvent: snap.waitingForEvent,
    error: snap.error,
    createdAtMs: snap.createdAtMs,
    updatedAtMs: snap.updatedAtMs,
    history: cleanHistory,
  };
}

export function serializeSnapshot(snapshot: WorkflowEngineSnapshot): string {
  const json = JSON.stringify(snapshot);
  if (utf8ByteLength(json) > MAX_SNAPSHOT_BYTES) {
    throw new WorkflowError('LIMIT_EXCEEDED', `Serialized snapshot exceeds MAX_SNAPSHOT_BYTES (${MAX_SNAPSHOT_BYTES})`);
  }
  return json;
}

export function deserializeSnapshot(raw: string): WorkflowEngineSnapshot {
  if (utf8ByteLength(raw) > MAX_SNAPSHOT_BYTES) {
    throw new WorkflowError('LIMIT_EXCEEDED', `Snapshot input exceeds MAX_SNAPSHOT_BYTES (${MAX_SNAPSHOT_BYTES})`);
  }
  let parsed: unknown;
  try {
    parsed = JSON.parse(raw);
  } catch (err) {
    throw new WorkflowError(
      'SNAPSHOT_ERROR',
      `Malformed snapshot JSON: ${err instanceof Error ? err.message : String(err)}`
    );
  }
  if (!isPlainObject(parsed)) {
    throw new WorkflowError('SNAPSHOT_ERROR', 'Snapshot missing schemaVersion: 1 or instances array');
  }
  for (const key of Object.getOwnPropertyNames(parsed)) {
    assertSafePropertyKey(key, 'snapshot');
  }
  if (parsed.schemaVersion !== 1 || !Array.isArray(parsed.instances)) {
    throw new WorkflowError('SNAPSHOT_ERROR', 'Snapshot missing schemaVersion: 1 or instances array');
  }
  if (parsed.instances.length > MAX_SNAPSHOT_INSTANCES) {
    throw new WorkflowError(
      'LIMIT_EXCEEDED',
      `Snapshot instances count (${parsed.instances.length}) exceeds MAX_SNAPSHOT_INSTANCES (${MAX_SNAPSHOT_INSTANCES})`
    );
  }
  const cleanInstances = new Array<WorkflowInstanceSnapshot>(parsed.instances.length);
  for (let i = 0; i < parsed.instances.length; i += 1) {
    cleanInstances[i] = sanitizeValue(parsed.instances[i], `snapshot.instances[${i}]`) as WorkflowInstanceSnapshot;
  }
  return {
    schemaVersion: 1,
    instances: cleanInstances,
  };
}
