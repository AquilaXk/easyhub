import { type EvalBudget, evaluateExpr, renderTemplate } from '../expr.js';
import { assertSafePropertyKey, createSafeRecord, sanitizeValue, type TransitionDef, WorkflowError } from '../ir.js';
import { MAX_SUBJECT_KEY_BYTES, utf8ByteLength } from '../limits.js';
import type { InstanceStatus, MutableInstance, WorkflowEvent, WorkflowInstanceSnapshot } from './types.js';

export function validateSubjectKey(subjectKey: string): void {
  if (typeof subjectKey !== 'string' || subjectKey.length === 0) {
    throw new WorkflowError('VALIDATION_ERROR', 'subjectKey must be a non-empty string');
  }
  assertSafePropertyKey(subjectKey, 'subjectKey');
  if (utf8ByteLength(subjectKey) > MAX_SUBJECT_KEY_BYTES) {
    throw new WorkflowError('LIMIT_EXCEEDED', `subjectKey exceeds MAX_SUBJECT_KEY_BYTES (${MAX_SUBJECT_KEY_BYTES})`);
  }
  for (let i = 0; i < subjectKey.length; i += 1) {
    const code = subjectKey.charCodeAt(i);
    if (code < 0x20 || code === 0x7f) {
      throw new WorkflowError('VALIDATION_ERROR', 'subjectKey contains control characters');
    }
  }
}

export function validateTimestamp(nowMs: number): void {
  if (typeof nowMs !== 'number' || !Number.isFinite(nowMs) || nowMs < 0) {
    throw new WorkflowError('VALIDATION_ERROR', `Invalid timestamp nowMs: ${String(nowMs)}`);
  }
}

export function isTerminalStatus(status: InstanceStatus): boolean {
  return status === 'completed' || status === 'failed' || status === 'cancelled';
}

export function isPlainObject(value: unknown): value is Record<string, unknown> {
  return value !== null && typeof value === 'object' && !Array.isArray(value);
}

export function clonePlain(value: unknown): unknown {
  if (value === null || typeof value !== 'object') return value;
  if (Array.isArray(value)) return value.map(clonePlain);
  const out: Record<string, unknown> = {};
  for (const key of Object.getOwnPropertyNames(value)) {
    assertSafePropertyKey(key, 'snapshot export');
    if (!Object.hasOwn(value, key)) continue;
    out[key] = clonePlain((value as Record<string, unknown>)[key]);
  }
  return out;
}

export function buildScope(
  instance: MutableInstance,
  event?: WorkflowEvent,
  result?: unknown
): Record<string, unknown> {
  const scope = createSafeRecord<unknown>();
  scope.ctx = instance.context;
  scope.subjectKey = instance.subjectKey;
  scope.state = instance.currentState;
  scope.loops = instance.loopCounts;
  if (event !== undefined) {
    const ev = createSafeRecord<unknown>();
    ev.name = event.name;
    ev.payload = event.payload ?? null;
    scope.event = ev;
  }
  if (result !== undefined) {
    scope.result = result;
  }
  return scope;
}

export function applyAssign(
  targetContext: Record<string, unknown>,
  assign: Readonly<Record<string, string>> | undefined,
  scope: Readonly<Record<string, unknown>>,
  budget: EvalBudget
): void {
  if (!assign) return;
  const staged: Array<[string, unknown]> = [];
  for (const key of Object.getOwnPropertyNames(assign)) {
    assertSafePropertyKey(key, 'context assignment');
    if (!Object.hasOwn(assign, key)) continue;
    const raw = assign[key];
    const value = raw.includes('{{') ? renderTemplate(raw, scope, budget) : evaluateExpr(raw, scope, budget);
    staged.push([key, sanitizeValue(value, `assign.${key}`)]);
  }
  for (let i = 0; i < staged.length; i += 1) {
    const [key, clean] = staged[i];
    targetContext[key] = clean;
  }
}

export function renderParams(
  params: Readonly<Record<string, unknown>> | undefined,
  scope: Readonly<Record<string, unknown>>,
  budget: EvalBudget
): Record<string, unknown> {
  const out = createSafeRecord<unknown>();
  if (!params) return out;

  function resolveValue(val: unknown): unknown {
    if (typeof val === 'string' && val.includes('{{')) {
      return renderTemplate(val, scope, budget);
    }
    if (Array.isArray(val)) {
      return val.map(resolveValue);
    }
    if (val !== null && typeof val === 'object') {
      const rec = createSafeRecord<unknown>();
      for (const k of Object.getOwnPropertyNames(val)) {
        assertSafePropertyKey(k, 'action params');
        if (!Object.hasOwn(val, k)) continue;
        rec[k] = resolveValue((val as Record<string, unknown>)[k]);
      }
      return rec;
    }
    return val;
  }

  for (const key of Object.getOwnPropertyNames(params)) {
    assertSafePropertyKey(key, 'action params');
    if (!Object.hasOwn(params, key)) continue;
    out[key] = resolveValue(params[key]);
  }
  return out;
}

export function pickTransition(
  transitions: readonly TransitionDef[],
  scope: Readonly<Record<string, unknown>>,
  budget: EvalBudget,
  eventName?: string
): TransitionDef | null {
  for (let i = 0; i < transitions.length; i += 1) {
    const tr = transitions[i];
    if (tr.event !== undefined && tr.event !== eventName) {
      continue;
    }
    if (tr.when !== undefined) {
      const matched = evaluateExpr(tr.when, scope, budget);
      if (!matched) {
        continue;
      }
    }
    return tr;
  }
  return null;
}

export function toSnapshot(instance: MutableInstance): WorkflowInstanceSnapshot {
  const loopCounts: Record<string, number> = {};
  for (const key of Object.getOwnPropertyNames(instance.loopCounts)) {
    assertSafePropertyKey(key, 'loopCounts');
    if (Object.hasOwn(instance.loopCounts, key)) {
      loopCounts[key] = instance.loopCounts[key];
    }
  }
  return {
    subjectKey: instance.subjectKey,
    workflowId: instance.workflowId,
    workflowVersion: 1,
    currentState: instance.currentState,
    status: instance.status,
    context: clonePlain(instance.context) as Record<string, unknown>,
    loopCounts,
    wakeAtMs: instance.wakeAtMs,
    waitingForEvent: instance.waitingForEvent,
    error: instance.error,
    createdAtMs: instance.createdAtMs,
    updatedAtMs: instance.updatedAtMs,
    history: instance.history.map((h) => ({ ...h })),
  };
}
