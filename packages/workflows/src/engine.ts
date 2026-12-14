import { createEvalBudget } from './expr.js';
import { assertNever, createSafeRecord, sanitizeValue, type StateNode, WorkflowError, type WorkflowIR } from './ir.js';
import { MAX_DURATION_MS, MAX_HISTORY_ENTRIES, MAX_SNAPSHOT_INSTANCES, MAX_TRANSITIONS_PER_TICK } from './limits.js';
import { validateWorkflow } from './validator.js';
import {
  applyAssign,
  buildScope,
  clonePlain,
  isPlainObject,
  isTerminalStatus,
  pickTransition,
  renderParams,
  toSnapshot,
  validateSubjectKey,
  validateTimestamp,
} from './engine/helpers.js';
import { deserializeSnapshot, restoreInstanceFromSnapshot, serializeSnapshot } from './engine/snapshot.js';
import type {
  ActionHandler,
  ActionInvocation,
  InstanceStatus,
  MutableInstance,
  TransitionRecord,
  WorkflowEngineSnapshot,
  WorkflowEvent,
  WorkflowInstanceSnapshot,
} from './engine/types.js';

export type {
  ActionHandler,
  ActionInvocation,
  InstanceStatus,
  TransitionRecord,
  WorkflowEngineSnapshot,
  WorkflowEvent,
  WorkflowInstanceSnapshot,
};
export { deserializeSnapshot, serializeSnapshot };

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
  async sendEvent(subjectKey: string, event: WorkflowEvent, nowMs: number): Promise<WorkflowInstanceSnapshot> {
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
      throw new WorkflowError(
        'RUNTIME_ERROR',
        `Instance "${subjectKey}" state "${instance.currentState}" is not wait_event`
      );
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
    const seenSubjects = new Set<string>();
    for (let i = 0; i < snapshot.instances.length; i += 1) {
      const restored = restoreInstanceFromSnapshot(snapshot.instances[i], i, engine.workflows, seenSubjects);
      seenSubjects.add(restored.subjectKey);
      engine.instances.set(restored.subjectKey, restored);
    }
    return engine;
  }

  private recordTransition(instance: MutableInstance, from: string, to: string, atMs: number, event?: string): void {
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
