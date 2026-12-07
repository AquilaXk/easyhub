import { parseExpr, validateTemplate } from './expr.js';
import {
  assertNever,
  assertSafePropertyKey,
  sanitizeValue,
  type StateNode,
  type TransitionDef,
  WorkflowError,
  type WorkflowIR,
} from './ir.js';
import {
  MAX_DURATION_MS,
  MAX_STATE_ID_BYTES,
  MAX_STATES,
  MAX_STEP_LOOPS,
  MAX_TRANSITIONS_PER_STATE,
  MAX_YAML_DEPTH,
  MAX_YAML_NODES,
  utf8ByteLength,
} from './limits.js';

const IDENT_PATTERN = /^[A-Za-z0-9._:-]+$/;

function validateIdentifier(id: string, label: string): void {
  if (typeof id !== 'string' || id.length === 0) {
    throw new WorkflowError('VALIDATION_ERROR', `${label} must be a non-empty string`);
  }
  assertSafePropertyKey(id, label);
  if (utf8ByteLength(id) > MAX_STATE_ID_BYTES) {
    throw new WorkflowError('LIMIT_EXCEEDED', `${label} "${id}" exceeds MAX_STATE_ID_BYTES (${MAX_STATE_ID_BYTES})`);
  }
  if (!IDENT_PATTERN.test(id)) {
    throw new WorkflowError('VALIDATION_ERROR', `${label} "${id}" contains disallowed characters`);
  }
}

function validateDuration(durationMs: number, label: string): void {
  if (
    typeof durationMs !== 'number' ||
    !Number.isInteger(durationMs) ||
    durationMs < 0 ||
    durationMs > MAX_DURATION_MS
  ) {
    throw new WorkflowError(
      'LIMIT_EXCEEDED',
      `${label} must be an integer in 0..=${MAX_DURATION_MS} ms (got ${String(durationMs)})`
    );
  }
}

function validateMaxLoops(maxLoops: number | undefined, stateId: string): boolean {
  if (maxLoops === undefined) return false;
  if (
    typeof maxLoops !== 'number' ||
    !Number.isInteger(maxLoops) ||
    maxLoops < 1 ||
    maxLoops > MAX_STEP_LOOPS
  ) {
    throw new WorkflowError(
      'VALIDATION_ERROR',
      `State "${stateId}" maxLoops must be an integer in 1..=${MAX_STEP_LOOPS} (got ${String(maxLoops)})`
    );
  }
  return true;
}

function validateAssignMap(assign: Readonly<Record<string, string>> | undefined, context: string): void {
  if (!assign) return;
  const keys = Object.getOwnPropertyNames(assign);
  for (let i = 0; i < keys.length; i += 1) {
    const key = keys[i];
    assertSafePropertyKey(key, `${context}.assign`);
    if (!Object.hasOwn(assign, key)) continue;
    const raw = assign[key];
    if (typeof raw !== 'string') {
      throw new WorkflowError('VALIDATION_ERROR', `${context}.assign["${key}"] must be a string`);
    }
    if (raw.includes('{{')) {
      validateTemplate(raw);
    } else {
      parseExpr(raw);
    }
  }
}

function validateTransitions(
  transitions: readonly TransitionDef[],
  stateId: string,
  stateIds: ReadonlySet<string>
): string[] {
  if (transitions.length > MAX_TRANSITIONS_PER_STATE) {
    throw new WorkflowError(
      'LIMIT_EXCEEDED',
      `State "${stateId}" has ${transitions.length} transitions (max ${MAX_TRANSITIONS_PER_STATE})`
    );
  }
  const targets: string[] = [];
  for (let i = 0; i < transitions.length; i += 1) {
    const tr = transitions[i];
    validateIdentifier(tr.target, `state "${stateId}" transition[${i}].target`);
    if (!stateIds.has(tr.target)) {
      throw new WorkflowError(
        'VALIDATION_ERROR',
        `State "${stateId}" transition[${i}] targets unknown state "${tr.target}"`
      );
    }
    if (tr.when !== undefined) {
      parseExpr(tr.when);
    }
    if (tr.event !== undefined) {
      validateIdentifier(tr.event, `state "${stateId}" transition[${i}].event`);
    }
    validateAssignMap(tr.assign, `state "${stateId}" transition[${i}]`);
    targets.push(tr.target);
  }
  return targets;
}

function validateActionParams(
  params: Readonly<Record<string, unknown>> | undefined,
  stateId: string
): void {
  if (params === undefined) return;
  if (params === null || typeof params !== 'object' || Array.isArray(params)) {
    throw new WorkflowError('VALIDATION_ERROR', `State "${stateId}".params must be an object`);
  }
  const clean = sanitizeValue(params, `state "${stateId}".params`, MAX_YAML_DEPTH, MAX_YAML_NODES);
  function walk(val: unknown): void {
    if (typeof val === 'string') {
      if (val.includes('{{')) {
        validateTemplate(val);
      }
      return;
    }
    if (Array.isArray(val)) {
      for (let i = 0; i < val.length; i += 1) {
        walk(val[i]);
      }
      return;
    }
    if (val !== null && typeof val === 'object') {
      for (const key of Object.getOwnPropertyNames(val)) {
        if (!Object.hasOwn(val, key)) continue;
        walk((val as Record<string, unknown>)[key]);
      }
    }
  }
  walk(clean);
}

function outgoingTargetsOf(node: StateNode, stateIds: ReadonlySet<string>): string[] {
  switch (node.kind) {
    case 'action': {
      validateIdentifier(node.action, `state "${node.id}".action`);
      validateActionParams(node.params, node.id);
      validateAssignMap(node.assign, `state "${node.id}"`);
      return validateTransitions(node.transitions, node.id, stateIds);
    }
    case 'wait_event': {
      validateIdentifier(node.event, `state "${node.id}".event`);
      const targets = validateTransitions(node.transitions, node.id, stateIds);
      if (node.timeoutMs !== undefined || node.timeoutTarget !== undefined) {
        if (node.timeoutMs === undefined || node.timeoutTarget === undefined) {
          throw new WorkflowError(
            'VALIDATION_ERROR',
            `State "${node.id}" must specify both timeoutMs and timeoutTarget together`
          );
        }
        validateDuration(node.timeoutMs, `state "${node.id}".timeoutMs`);
        validateIdentifier(node.timeoutTarget, `state "${node.id}".timeoutTarget`);
        if (!stateIds.has(node.timeoutTarget)) {
          throw new WorkflowError(
            'VALIDATION_ERROR',
            `State "${node.id}" timeoutTarget "${node.timeoutTarget}" does not exist`
          );
        }
        if (targets.length + 1 > MAX_TRANSITIONS_PER_STATE) {
          throw new WorkflowError(
            'LIMIT_EXCEEDED',
            `State "${node.id}" exceeds MAX_TRANSITIONS_PER_STATE (${MAX_TRANSITIONS_PER_STATE}) including timeoutTarget`
          );
        }
        targets.push(node.timeoutTarget);
      }
      return targets;
    }
    case 'delay': {
      validateDuration(node.durationMs, `state "${node.id}".durationMs`);
      validateIdentifier(node.target, `state "${node.id}".target`);
      if (!stateIds.has(node.target)) {
        throw new WorkflowError('VALIDATION_ERROR', `State "${node.id}" targets unknown state "${node.target}"`);
      }
      return [node.target];
    }
    case 'branch': {
      return validateTransitions(node.transitions, node.id, stateIds);
    }
    case 'terminal': {
      if (node.outcome !== 'completed' && node.outcome !== 'failed' && node.outcome !== 'cancelled') {
        throw new WorkflowError('VALIDATION_ERROR', `State "${node.id}" has invalid terminal outcome`);
      }
      return [];
    }
    default:
      return assertNever(node, 'state node kind');
  }
}

const COLOR_WHITE = 0;
const COLOR_GRAY = 1;
const COLOR_BLACK = 2;

/**
 * Verifies with 3-color DFS that every directed cycle in `ir` passes through at least one
 * state with a valid `maxLoops` bound (`1..=MAX_STEP_LOOPS`).
 *
 * Graph invariant: every cycle in G contains a bounded state <=> G \ BoundedStates is a DAG.
 * Checking G \ BoundedStates via 3-color DFS is O(V + E) and catches shortcut cycles as well.
 */
function verifyBoundedCycles(
  adjacency: ReadonlyMap<string, readonly string[]>,
  boundedStates: ReadonlySet<string>
): void {
  const color = new Map<string, number>();
  for (const id of adjacency.keys()) {
    if (!boundedStates.has(id)) {
      color.set(id, COLOR_WHITE);
    }
  }

  const stack: string[] = [];
  const stackIndex = new Map<string, number>();

  function dfs(u: string): void {
    color.set(u, COLOR_GRAY);
    stackIndex.set(u, stack.length);
    stack.push(u);

    const neighbors = adjacency.get(u) ?? [];
    for (let i = 0; i < neighbors.length; i += 1) {
      const v = neighbors[i];
      if (boundedStates.has(v)) {
        // Any cycle crossing a bounded state is guarded by its maxLoops cap.
        continue;
      }
      const c = color.get(v) ?? COLOR_WHITE;
      if (c === COLOR_GRAY) {
        const start = stackIndex.get(v) ?? 0;
        const cycle = [...stack.slice(start), v].join(' -> ');
        throw new WorkflowError(
          'UNBOUNDED_CYCLE',
          `Unbounded cycle detected (${cycle}); at least one state in every cycle must declare maxLoops (1..=${MAX_STEP_LOOPS})`
        );
      }
      if (c === COLOR_WHITE) {
        dfs(v);
      }
    }

    stack.pop();
    stackIndex.delete(u);
    color.set(u, COLOR_BLACK);
  }

  for (const id of color.keys()) {
    if (color.get(id) === COLOR_WHITE) {
      dfs(id);
    }
  }
}

/**
 * Validates a [`WorkflowIR`] fail-closed: bounds, identifiers, targets, expressions,
 * durations, and 3-color DFS bounded-cycle verification.
 */
export function validateWorkflow(ir: WorkflowIR): WorkflowIR {
  if (ir.version !== 1) {
    throw new WorkflowError('VALIDATION_ERROR', `Unsupported workflow version: ${String(ir.version)}`);
  }
  validateIdentifier(ir.id, 'workflow.id');
  validateIdentifier(ir.initial, 'workflow.initial');

  const keys = Object.getOwnPropertyNames(ir.states);
  if (keys.length === 0) {
    throw new WorkflowError('VALIDATION_ERROR', 'Workflow must declare at least one state');
  }
  if (keys.length > MAX_STATES) {
    throw new WorkflowError('LIMIT_EXCEEDED', `Workflow has ${keys.length} states (max ${MAX_STATES})`);
  }

  const stateIds = new Set<string>();
  for (let i = 0; i < keys.length; i += 1) {
    const key = keys[i];
    validateIdentifier(key, 'state id');
    if (!Object.hasOwn(ir.states, key)) continue;
    const node = ir.states[key];
    if (!node || node.id !== key) {
      throw new WorkflowError('VALIDATION_ERROR', `State key "${key}" does not match node.id "${node?.id ?? ''}"`);
    }
    stateIds.add(key);
  }

  if (!stateIds.has(ir.initial)) {
    throw new WorkflowError('VALIDATION_ERROR', `Initial state "${ir.initial}" is not defined in states`);
  }

  const adjacency = new Map<string, readonly string[]>();
  const boundedStates = new Set<string>();

  for (const key of stateIds) {
    const node = ir.states[key];
    const hasLoopBound =
      node.kind === 'terminal' ? false : validateMaxLoops(node.maxLoops, node.id);
    if (hasLoopBound) {
      boundedStates.add(key);
    }
    const targets = outgoingTargetsOf(node, stateIds);
    adjacency.set(key, targets);
  }

  verifyBoundedCycles(adjacency, boundedStates);
  return ir;
}
