import { FORBIDDEN_PROPERTY_KEYS } from './limits.js';

export type WorkflowErrorCode =
  | 'LIMIT_EXCEEDED'
  | 'PARSE_ERROR'
  | 'VALIDATION_ERROR'
  | 'UNBOUNDED_CYCLE'
  | 'PROTOTYPE_POLLUTION'
  | 'EXPR_ERROR'
  | 'RUNTIME_ERROR'
  | 'SNAPSHOT_ERROR';

export class WorkflowError extends Error {
  readonly code: WorkflowErrorCode;

  constructor(code: WorkflowErrorCode, message: string) {
    super(message);
    this.name = 'WorkflowError';
    this.code = code;
  }
}

export type TerminalOutcome = 'completed' | 'failed' | 'cancelled';

export interface TransitionDef {
  readonly target: string;
  readonly when?: string;
  readonly event?: string;
  readonly assign?: Readonly<Record<string, string>>;
}

export interface ActionState {
  readonly kind: 'action';
  readonly id: string;
  readonly action: string;
  readonly params?: Readonly<Record<string, unknown>>;
  readonly assign?: Readonly<Record<string, string>>;
  readonly maxLoops?: number;
  readonly transitions: readonly TransitionDef[];
}

export interface WaitEventState {
  readonly kind: 'wait_event';
  readonly id: string;
  readonly event: string;
  readonly timeoutMs?: number;
  readonly timeoutTarget?: string;
  readonly maxLoops?: number;
  readonly transitions: readonly TransitionDef[];
}

export interface DelayState {
  readonly kind: 'delay';
  readonly id: string;
  readonly durationMs: number;
  readonly target: string;
  readonly maxLoops?: number;
}

export interface BranchState {
  readonly kind: 'branch';
  readonly id: string;
  readonly maxLoops?: number;
  readonly transitions: readonly TransitionDef[];
}

export interface TerminalState {
  readonly kind: 'terminal';
  readonly id: string;
  readonly outcome: TerminalOutcome;
}

export type StateNode = ActionState | WaitEventState | DelayState | BranchState | TerminalState;

export interface WorkflowIR {
  readonly version: 1;
  readonly id: string;
  readonly initial: string;
  readonly states: Readonly<Record<string, StateNode>>;
}

export function assertNever(value: never, context: string): never {
  throw new WorkflowError('VALIDATION_ERROR', `Unhandled ${context}: ${String(value)}`);
}

export function assertSafePropertyKey(key: string, context: string): void {
  if (FORBIDDEN_PROPERTY_KEYS.has(key)) {
    throw new WorkflowError('PROTOTYPE_POLLUTION', `Forbidden property key "${key}" in ${context}`);
  }
}

export function createSafeRecord<T>(): Record<string, T> {
  return Object.create(null) as Record<string, T>;
}

/**
 * Recursively clones a JSON-compatible value into null-prototype objects while rejecting
 * prototype-pollution keys and exceeding depth/node limits.
 */
export function sanitizeValue(
  value: unknown,
  context: string,
  maxDepth = 32,
  maxNodes = 4_096
): unknown {
  let nodes = 0;

  function visit(current: unknown, depth: number): unknown {
    if (depth > maxDepth) {
      throw new WorkflowError('LIMIT_EXCEEDED', `${context} exceeds max nesting depth (${maxDepth})`);
    }
    nodes += 1;
    if (nodes > maxNodes) {
      throw new WorkflowError('LIMIT_EXCEEDED', `${context} exceeds max node count (${maxNodes})`);
    }
    if (
      current === null ||
      typeof current === 'boolean' ||
      typeof current === 'string'
    ) {
      return current;
    }
    if (typeof current === 'number') {
      if (!Number.isFinite(current)) {
        throw new WorkflowError('VALIDATION_ERROR', `Non-finite number in ${context}`);
      }
      return current;
    }
    if (Array.isArray(current)) {
      const out: unknown[] = [];
      for (let i = 0; i < current.length; i += 1) {
        out.push(visit(current[i], depth + 1));
      }
      return out;
    }
    if (typeof current === 'object') {
      const record = createSafeRecord<unknown>();
      const keys = Object.getOwnPropertyNames(current);
      for (let i = 0; i < keys.length; i += 1) {
        const key = keys[i];
        assertSafePropertyKey(key, context);
        if (!Object.hasOwn(current, key)) continue;
        record[key] = visit((current as Record<string, unknown>)[key], depth + 1);
      }
      return record;
    }
    throw new WorkflowError('VALIDATION_ERROR', `Unsupported value type (${typeof current}) in ${context}`);
  }

  return visit(value, 0);
}
