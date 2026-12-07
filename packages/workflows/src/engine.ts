import { createEvalBudget, type EvalBudget, evaluateExpr, renderTemplate } from './expr.js';
import {
  assertNever,
  assertSafePropertyKey,
  createSafeRecord,
  sanitizeValue,
  type StateNode,
  type TransitionDef,
  WorkflowError,
  type WorkflowIR,
} from './ir.js';
import {
  MAX_DURATION_MS,
  MAX_HISTORY_ENTRIES,
  MAX_SNAPSHOT_BYTES,
  MAX_SNAPSHOT_INSTANCES,
  MAX_STATES,
  MAX_STEP_LOOPS,
  MAX_SUBJECT_KEY_BYTES,
  MAX_TRANSITIONS_PER_TICK,
  utf8ByteLength,
} from './limits.js';
import { validateWorkflow } from './validator.js';

export type InstanceStatus =
  | 'running'
  | 'waiting_event'
  | 'waiting_delay'
  | 'completed'
  | 'failed'
  | 'cancelled';

export interface TransitionRecord {
  readonly from: string;
  readonly to: string;
  readonly atMs: number;
  readonly event?: string;
}

export interface WorkflowEvent {
  readonly name: string;
  readonly payload?: unknown;
}

export interface ActionInvocation {
  readonly workflowId: string;
  readonly subjectKey: string;
  readonly stateId: string;
  readonly action: string;
  readonly params: Readonly<Record<string, unknown>>;
  readonly context: Readonly<Record<string, unknown>>;
  readonly nowMs: number;
}

export type ActionHandler = (invocation: ActionInvocation) => unknown | Promise<unknown>;

export interface WorkflowInstanceSnapshot {
  readonly subjectKey: string;
  readonly workflowId: string;
  readonly workflowVersion: 1;
  readonly currentState: string;
  readonly status: InstanceStatus;
  readonly context: Record<string, unknown>;
  readonly loopCounts: Record<string, number>;
  readonly wakeAtMs: number | null;
  readonly waitingForEvent: string | null;
  readonly error: string | null;
  readonly createdAtMs: number;
  readonly updatedAtMs: number;
  readonly history: readonly TransitionRecord[];
}

export interface WorkflowEngineSnapshot {
  readonly schemaVersion: 1;
  readonly instances: readonly WorkflowInstanceSnapshot[];
}

interface MutableInstance {
  subjectKey: string;
  workflowId: string;
  workflowVersion: 1;
  currentState: string;
  status: InstanceStatus;
  context: Record<string, unknown>;
  loopCounts: Record<string, number>;
  wakeAtMs: number | null;
  waitingForEvent: string | null;
  error: string | null;
  createdAtMs: number;
  updatedAtMs: number;
  history: TransitionRecord[];
}

function validateSubjectKey(subjectKey: string): void {
  if (typeof subjectKey !== 'string' || subjectKey.length === 0) {
    throw new WorkflowError('VALIDATION_ERROR', 'subjectKey must be a non-empty string');
  }
  assertSafePropertyKey(subjectKey, 'subjectKey');
  if (utf8ByteLength(subjectKey) > MAX_SUBJECT_KEY_BYTES) {
    throw new WorkflowError(
      'LIMIT_EXCEEDED',
      `subjectKey exceeds MAX_SUBJECT_KEY_BYTES (${MAX_SUBJECT_KEY_BYTES})`
    );
  }
  for (let i = 0; i < subjectKey.length; i += 1) {
    const code = subjectKey.charCodeAt(i);
    if (code < 0x20 || code === 0x7f) {
      throw new WorkflowError('VALIDATION_ERROR', 'subjectKey contains control characters');
    }
  }
}

function validateTimestamp(nowMs: number): void {
  if (typeof nowMs !== 'number' || !Number.isFinite(nowMs) || nowMs < 0) {
    throw new WorkflowError('VALIDATION_ERROR', `Invalid timestamp nowMs: ${String(nowMs)}`);
  }
}

function isTerminalStatus(status: InstanceStatus): boolean {
  return status === 'completed' || status === 'failed' || status === 'cancelled';
}

function clonePlain(value: unknown): unknown {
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

function buildScope(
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

function isPlainObject(value: unknown): value is Record<string, unknown> {
  return value !== null && typeof value === 'object' && !Array.isArray(value);
}

function applyAssign(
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
    const value = raw.includes('{{')
      ? renderTemplate(raw, scope, budget)
      : evaluateExpr(raw, scope, budget);
    staged.push([key, sanitizeValue(value, `assign.${key}`)]);
  }
  for (let i = 0; i < staged.length; i += 1) {
    const [key, clean] = staged[i];
    targetContext[key] = clean;
  }
}

function renderParams(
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

function pickTransition(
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

function toSnapshot(instance: MutableInstance): WorkflowInstanceSnapshot {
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

export class WorkflowEngine {
  private readonly workflows = new Map<string, WorkflowIR>();
  private readonly instances = new Map<string, MutableInstance>();
  private readonly activeSubjects = new Set<string>();
  private readonly actionHandler: ActionHandler;

  constructor(options?: {
    workflows?: readonly WorkflowIR[];
    actionHandler?: ActionHandler;
  }) {
    this.actionHandler =
      options?.actionHandler ??
      (({ action }) => {
        throw new WorkflowError('RUNTIME_ERROR', `No actionHandler registered for action "${action}"`);
      });
    if (options?.workflows) {
      for (const ir of options.workflows) {
        this.registerWorkflow(ir);
      }
    }
  }

  registerWorkflow(ir: WorkflowIR): void {
    const validated = validateWorkflow(ir);
    this.workflows.set(validated.id, validated);
  }

  getWorkflow(workflowId: string): WorkflowIR | undefined {
    return this.workflows.get(workflowId);
  }

  getInstance(subjectKey: string): WorkflowInstanceSnapshot | undefined {
    const instance = this.instances.get(subjectKey);
    return instance ? toSnapshot(instance) : undefined;
  }

  listInstances(): readonly WorkflowInstanceSnapshot[] {
    return [...this.instances.values()].map(toSnapshot);
  }

  /**
   * Starts a durable workflow instance keyed by `subjectKey` and advances until it waits
   * on an external event/delay or reaches a terminal state.
   */
  async start(
    workflowId: string,
    subjectKey: string,
    initialContext: Readonly<Record<string, unknown>> = {},
    nowMs = 0
  ): Promise<WorkflowInstanceSnapshot> {
    validateSubjectKey(subjectKey);
    validateTimestamp(nowMs);
    const ir = this.workflows.get(workflowId);
    if (!ir) {
      throw new WorkflowError('RUNTIME_ERROR', `Workflow "${workflowId}" is not registered`);
    }
    if (this.instances.has(subjectKey)) {
      throw new WorkflowError('RUNTIME_ERROR', `Instance for subjectKey "${subjectKey}" already exists`);
    }

    if (!isPlainObject(initialContext)) {
      throw new WorkflowError('VALIDATION_ERROR', 'initialContext must be a plain object');
    }
    const sanitizedContext = sanitizeValue(initialContext, 'initialContext') as Record<string, unknown>;
    const instance: MutableInstance = {
      subjectKey,
      workflowId: ir.id,
      workflowVersion: 1,
      currentState: ir.initial,
      status: 'running',
      context: sanitizedContext,
      loopCounts: createSafeRecord<number>(),
      wakeAtMs: null,
      waitingForEvent: null,
      error: null,
      createdAtMs: nowMs,
      updatedAtMs: nowMs,
      history: [],
    };
    this.instances.set(subjectKey, instance);

    await this.drive(ir, instance, nowMs, 0);
    return toSnapshot(instance);
  }

  /**
   * Delivers an external event to a `waiting_event` instance and advances it.
   */
  async sendEvent(
    subjectKey: string,
    event: WorkflowEvent,
    nowMs: number
  ): Promise<WorkflowInstanceSnapshot> {
    validateSubjectKey(subjectKey);
    validateTimestamp(nowMs);
    const instance = this.instances.get(subjectKey);
    if (!instance) {
      throw new WorkflowError('RUNTIME_ERROR', `Unknown instance subjectKey "${subjectKey}"`);
    }
    const ir = this.workflows.get(instance.workflowId);
    if (!ir) {
      throw new WorkflowError('RUNTIME_ERROR', `Workflow "${instance.workflowId}" is not registered`);
    }
    if (isTerminalStatus(instance.status)) {
      return toSnapshot(instance);
    }
    if (this.activeSubjects.has(subjectKey)) {
      throw new WorkflowError('RUNTIME_ERROR', `Instance "${subjectKey}" is currently executing an action`);
    }
    if (instance.status !== 'waiting_event') {
      throw new WorkflowError(
        'RUNTIME_ERROR',
        `Instance "${subjectKey}" is in status "${instance.status}", not "waiting_event"`
      );
    }

    const node = ir.states[instance.currentState];
    if (!node || node.kind !== 'wait_event') {
      throw new WorkflowError('RUNTIME_ERROR', `Instance "${subjectKey}" state "${instance.currentState}" is not wait_event`);
    }
    if (node.event !== event.name) {
      return toSnapshot(instance);
    }

    const cleanEvent: WorkflowEvent = {
      name: event.name,
      payload: sanitizeValue(event.payload ?? null, 'event.payload'),
    };
    const budget = createEvalBudget();
    const scope = buildScope(instance, cleanEvent);
    const chosen = pickTransition(node.transitions, scope, budget, cleanEvent.name);
    if (!chosen) {
      return toSnapshot(instance);
    }

    applyAssign(instance.context, chosen.assign, scope, budget);
    this.recordTransition(instance, node.id, chosen.target, nowMs, cleanEvent.name);
    instance.currentState = chosen.target;
    instance.status = 'running';
    instance.wakeAtMs = null;
    instance.waitingForEvent = null;
    instance.updatedAtMs = nowMs;

    await this.drive(ir, instance, nowMs, 1);
    return toSnapshot(instance);
  }

  /**
   * Advances time-based transitions (`delay` wakeups and `wait_event` timeouts) at `nowMs`.
   */
  async tick(subjectKey: string, nowMs: number): Promise<WorkflowInstanceSnapshot> {
    validateSubjectKey(subjectKey);
    validateTimestamp(nowMs);
    const instance = this.instances.get(subjectKey);
    if (!instance) {
      throw new WorkflowError('RUNTIME_ERROR', `Unknown instance subjectKey "${subjectKey}"`);
    }
    const ir = this.workflows.get(instance.workflowId);
    if (!ir) {
      throw new WorkflowError('RUNTIME_ERROR', `Workflow "${instance.workflowId}" is not registered`);
    }
    if (isTerminalStatus(instance.status) || this.activeSubjects.has(subjectKey)) {
      return toSnapshot(instance);
    }

    switch (instance.status) {
      case 'waiting_delay': {
        if (instance.wakeAtMs === null || nowMs < instance.wakeAtMs) {
          return toSnapshot(instance);
        }
        const node = ir.states[instance.currentState];
        if (!node || node.kind !== 'delay') {
          throw new WorkflowError('RUNTIME_ERROR', `State "${instance.currentState}" is not a delay state`);
        }
        this.recordTransition(instance, node.id, node.target, nowMs);
        instance.currentState = node.target;
        instance.status = 'running';
        instance.wakeAtMs = null;
        instance.updatedAtMs = nowMs;
        await this.drive(ir, instance, nowMs, 1);
        return toSnapshot(instance);
      }
      case 'waiting_event': {
        if (instance.wakeAtMs === null || nowMs < instance.wakeAtMs) {
          return toSnapshot(instance);
        }
        const node = ir.states[instance.currentState];
        if (!node || node.kind !== 'wait_event' || !node.timeoutTarget) {
          return toSnapshot(instance);
        }
        this.recordTransition(instance, node.id, node.timeoutTarget, nowMs, '$timeout');
        instance.currentState = node.timeoutTarget;
        instance.status = 'running';
        instance.wakeAtMs = null;
        instance.waitingForEvent = null;
        instance.updatedAtMs = nowMs;
        await this.drive(ir, instance, nowMs, 1);
        return toSnapshot(instance);
      }
      case 'running': {
        await this.drive(ir, instance, nowMs, 0);
        return toSnapshot(instance);
      }
      case 'completed':
      case 'failed':
      case 'cancelled':
        return toSnapshot(instance);
      default:
        return assertNever(instance.status, 'instance status');
    }
  }

  cancel(subjectKey: string, nowMs: number): WorkflowInstanceSnapshot {
    validateSubjectKey(subjectKey);
    validateTimestamp(nowMs);
    const instance = this.instances.get(subjectKey);
    if (!instance) {
      throw new WorkflowError('RUNTIME_ERROR', `Unknown instance subjectKey "${subjectKey}"`);
    }
    if (!isTerminalStatus(instance.status)) {
      instance.status = 'cancelled';
      instance.wakeAtMs = null;
      instance.waitingForEvent = null;
      instance.updatedAtMs = nowMs;
    }
    return toSnapshot(instance);
  }

  exportSnapshot(): WorkflowEngineSnapshot {
    const instances = [...this.instances.values()]
      .sort((a, b) => a.subjectKey.localeCompare(b.subjectKey))
      .map(toSnapshot);
    return {
      schemaVersion: 1,
      instances,
    };
  }

  static restore(
    snapshot: WorkflowEngineSnapshot,
    options: {
      workflows: readonly WorkflowIR[];
      actionHandler?: ActionHandler;
    }
  ): WorkflowEngine {
    if (!isPlainObject(snapshot) || snapshot.schemaVersion !== 1 || !Array.isArray(snapshot.instances)) {
      throw new WorkflowError('SNAPSHOT_ERROR', 'Invalid workflow engine snapshot schema');
    }
    if (snapshot.instances.length > MAX_SNAPSHOT_INSTANCES) {
      throw new WorkflowError(
        'LIMIT_EXCEEDED',
        `Snapshot instances count (${snapshot.instances.length}) exceeds MAX_SNAPSHOT_INSTANCES (${MAX_SNAPSHOT_INSTANCES})`
      );
    }
    const engine = new WorkflowEngine(options);
    const validStatuses: ReadonlySet<string> = new Set([
      'running',
      'waiting_event',
      'waiting_delay',
      'completed',
      'failed',
      'cancelled',
    ]);

    for (let i = 0; i < snapshot.instances.length; i += 1) {
      const rawSnap = snapshot.instances[i] as unknown;
      if (!isPlainObject(rawSnap)) {
        throw new WorkflowError('SNAPSHOT_ERROR', `Snapshot instance at index ${i} must be an object`);
      }
      const snap = rawSnap as unknown as WorkflowInstanceSnapshot;
      if (snap.workflowVersion !== 1) {
        throw new WorkflowError(
          'SNAPSHOT_ERROR',
          `Unsupported snapshot workflowVersion "${String(snap.workflowVersion)}" at index ${i}`
        );
      }
      validateSubjectKey(snap.subjectKey);
      if (engine.instances.has(snap.subjectKey)) {
        throw new WorkflowError('SNAPSHOT_ERROR', `Duplicate subjectKey "${snap.subjectKey}" in snapshot`);
      }
      if (typeof snap.workflowId !== 'string') {
        throw new WorkflowError('SNAPSHOT_ERROR', `Malformed workflowId at index ${i}`);
      }
      const ir = engine.workflows.get(snap.workflowId);
      if (!ir) {
        throw new WorkflowError(
          'SNAPSHOT_ERROR',
          `Snapshot references unregistered workflow "${snap.workflowId}"`
        );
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
          throw new WorkflowError(
            'LIMIT_EXCEEDED',
            `Snapshot wakeAtMs delta exceeds MAX_DURATION_MS (${MAX_DURATION_MS})`
          );
        }
      }
      if (snap.waitingForEvent !== null && typeof snap.waitingForEvent !== 'string') {
        throw new WorkflowError('SNAPSHOT_ERROR', `Snapshot waitingForEvent must be a string or null for "${snap.subjectKey}"`);
      }
      if (snap.error !== null && typeof snap.error !== 'string') {
        throw new WorkflowError('SNAPSHOT_ERROR', `Snapshot error must be a string or null for "${snap.subjectKey}"`);
      }
      if (typeof snap.status !== 'string' || !validStatuses.has(snap.status)) {
        throw new WorkflowError('SNAPSHOT_ERROR', `Invalid instance status "${String(snap.status)}"`);
      }

      const currentNode = ir.states[snap.currentState];
      if (snap.status === 'waiting_delay' && (currentNode.kind !== 'delay' || snap.wakeAtMs === null)) {
        throw new WorkflowError(
          'SNAPSHOT_ERROR',
          `Snapshot waiting_delay requires a delay state with non-null wakeAtMs for "${snap.subjectKey}"`
        );
      }
      if (snap.status === 'waiting_event' && (currentNode.kind !== 'wait_event' || snap.waitingForEvent !== currentNode.event)) {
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

      if (!Array.isArray(snap.history) || snap.history.length > MAX_HISTORY_ENTRIES) {
        throw new WorkflowError('SNAPSHOT_ERROR', 'Snapshot history is invalid or exceeds MAX_HISTORY_ENTRIES');
      }
      const cleanHistory: TransitionRecord[] = [];
      for (let j = 0; j < snap.history.length; j += 1) {
        const entry = snap.history[j] as unknown;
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

      engine.instances.set(snap.subjectKey, {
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
      });
    }
    return engine;
  }

  private recordTransition(
    instance: MutableInstance,
    from: string,
    to: string,
    atMs: number,
    event?: string
  ): void {
    const rec: TransitionRecord = event !== undefined ? { from, to, atMs, event } : { from, to, atMs };
    instance.history.push(rec);
    if (instance.history.length > MAX_HISTORY_ENTRIES) {
      instance.history.splice(0, instance.history.length - MAX_HISTORY_ENTRIES);
    }
  }

  private enforceLoopBound(instance: MutableInstance, node: StateNode): void {
    if (node.kind === 'terminal' || node.maxLoops === undefined) {
      return;
    }
    const nextCount = (instance.loopCounts[node.id] ?? 0) + 1;
    if (nextCount > node.maxLoops) {
      const err = new WorkflowError(
        'LIMIT_EXCEEDED',
        `State "${node.id}" exceeded maxLoops (${node.maxLoops}) for subject "${instance.subjectKey}"`
      );
      instance.status = 'failed';
      instance.error = err.message;
      throw err;
    }
    instance.loopCounts[node.id] = nextCount;
  }

  private async drive(
    ir: WorkflowIR,
    instance: MutableInstance,
    nowMs: number,
    initialTransitions: number
  ): Promise<void> {
    if (this.activeSubjects.has(instance.subjectKey)) {
      return;
    }
    this.activeSubjects.add(instance.subjectKey);
    let transitionsThisTick = initialTransitions;

    try {
      while (instance.status === 'running') {
        const node = ir.states[instance.currentState];
        if (!node) {
          throw new WorkflowError('RUNTIME_ERROR', `Unknown state "${instance.currentState}"`);
        }

        this.enforceLoopBound(instance, node);

        switch (node.kind) {
          case 'terminal': {
            instance.status = node.outcome;
            instance.wakeAtMs = null;
            instance.waitingForEvent = null;
            instance.updatedAtMs = nowMs;
            return;
          }
          case 'delay': {
            if (node.durationMs > MAX_DURATION_MS) {
              throw new WorkflowError('LIMIT_EXCEEDED', `Delay exceeds MAX_DURATION_MS (${MAX_DURATION_MS})`);
            }
            if (node.durationMs === 0) {
              transitionsThisTick += 1;
              if (transitionsThisTick > MAX_TRANSITIONS_PER_TICK) {
                throw new WorkflowError(
                  'LIMIT_EXCEEDED',
                  `Exceeded MAX_TRANSITIONS_PER_TICK (${MAX_TRANSITIONS_PER_TICK}) for subject "${instance.subjectKey}"`
                );
              }
              this.recordTransition(instance, node.id, node.target, nowMs);
              instance.currentState = node.target;
              instance.updatedAtMs = nowMs;
              break;
            }
            instance.status = 'waiting_delay';
            instance.wakeAtMs = nowMs + node.durationMs;
            instance.waitingForEvent = null;
            instance.updatedAtMs = nowMs;
            return;
          }
          case 'wait_event': {
            instance.status = 'waiting_event';
            instance.waitingForEvent = node.event;
            instance.wakeAtMs = node.timeoutMs !== undefined ? nowMs + node.timeoutMs : null;
            instance.updatedAtMs = nowMs;
            return;
          }
          case 'branch': {
            const budget = createEvalBudget();
            const scope = buildScope(instance);
            const chosen = pickTransition(node.transitions, scope, budget);
            if (!chosen) {
              throw new WorkflowError('RUNTIME_ERROR', `No matching transition from branch state "${node.id}"`);
            }
            transitionsThisTick += 1;
            if (transitionsThisTick > MAX_TRANSITIONS_PER_TICK) {
              throw new WorkflowError(
                'LIMIT_EXCEEDED',
                `Exceeded MAX_TRANSITIONS_PER_TICK (${MAX_TRANSITIONS_PER_TICK}) for subject "${instance.subjectKey}"`
              );
            }
            applyAssign(instance.context, chosen.assign, scope, budget);
            this.recordTransition(instance, node.id, chosen.target, nowMs);
            instance.currentState = chosen.target;
            instance.updatedAtMs = nowMs;
            break;
          }
          case 'action': {
            const budget = createEvalBudget();
            const preScope = buildScope(instance);
            const resolvedParams = renderParams(node.params, preScope, budget);
            const rawResult = await this.actionHandler({
              workflowId: ir.id,
              subjectKey: instance.subjectKey,
              stateId: node.id,
              action: node.action,
              params: resolvedParams,
              context: clonePlain(instance.context) as Record<string, unknown>,
              nowMs,
            });
            if (instance.status !== 'running') {
              return;
            }
            const cleanResult = sanitizeValue(rawResult ?? null, `action "${node.action}" result`);
            const postScope = buildScope(instance, undefined, cleanResult);
            applyAssign(instance.context, node.assign, postScope, budget);

            const chosen = pickTransition(node.transitions, postScope, budget);
            if (!chosen) {
              throw new WorkflowError('RUNTIME_ERROR', `No matching transition from action state "${node.id}"`);
            }
            transitionsThisTick += 1;
            if (transitionsThisTick > MAX_TRANSITIONS_PER_TICK) {
              throw new WorkflowError(
                'LIMIT_EXCEEDED',
                `Exceeded MAX_TRANSITIONS_PER_TICK (${MAX_TRANSITIONS_PER_TICK}) for subject "${instance.subjectKey}"`
              );
            }
            applyAssign(instance.context, chosen.assign, postScope, budget);
            this.recordTransition(instance, node.id, chosen.target, nowMs);
            instance.currentState = chosen.target;
            instance.updatedAtMs = nowMs;
            break;
          }
          default:
            return assertNever(node, 'state node kind');
        }
      }
    } catch (err) {
      if (instance.status !== 'cancelled') {
        instance.status = 'failed';
        instance.wakeAtMs = null;
        instance.waitingForEvent = null;
        instance.error = err instanceof Error ? err.message : String(err);
        instance.updatedAtMs = nowMs;
      }
      throw err;
    } finally {
      this.activeSubjects.delete(instance.subjectKey);
    }
  }
}

export function serializeSnapshot(snapshot: WorkflowEngineSnapshot): string {
  const json = JSON.stringify(snapshot);
  if (utf8ByteLength(json) > MAX_SNAPSHOT_BYTES) {
    throw new WorkflowError(
      'LIMIT_EXCEEDED',
      `Serialized snapshot exceeds MAX_SNAPSHOT_BYTES (${MAX_SNAPSHOT_BYTES})`
    );
  }
  return json;
}

export function deserializeSnapshot(raw: string): WorkflowEngineSnapshot {
  if (utf8ByteLength(raw) > MAX_SNAPSHOT_BYTES) {
    throw new WorkflowError(
      'LIMIT_EXCEEDED',
      `Snapshot input exceeds MAX_SNAPSHOT_BYTES (${MAX_SNAPSHOT_BYTES})`
    );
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
    cleanInstances[i] = sanitizeValue(
      parsed.instances[i],
      `snapshot.instances[${i}]`
    ) as WorkflowInstanceSnapshot;
  }
  return {
    schemaVersion: 1,
    instances: cleanInstances,
  };
}
