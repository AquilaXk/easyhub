import {
  assertSafePropertyKey,
  createSafeRecord,
  sanitizeValue,
  type StateNode,
  type TerminalOutcome,
  type TransitionDef,
  WorkflowError,
  type WorkflowIR,
} from './ir.js';
import { validateWorkflow } from './validator.js';

export interface ActionStateInput {
  readonly action: string;
  readonly params?: Readonly<Record<string, unknown>>;
  readonly assign?: Readonly<Record<string, string>>;
  readonly maxLoops?: number;
  readonly transitions: readonly TransitionDef[];
}

export interface WaitEventStateInput {
  readonly event: string;
  readonly timeoutMs?: number;
  readonly timeoutTarget?: string;
  readonly maxLoops?: number;
  readonly transitions: readonly TransitionDef[];
}

export interface DelayStateInput {
  readonly durationMs: number;
  readonly target: string;
  readonly maxLoops?: number;
}

export interface BranchStateInput {
  readonly maxLoops?: number;
  readonly transitions: readonly TransitionDef[];
}

/**
 * Fluent TypeScript DSL builder producing a validated [`WorkflowIR`].
 */
export class WorkflowBuilder {
  private readonly workflowId: string;
  private initialState: string | null = null;
  private readonly states = createSafeRecord<StateNode>();

  constructor(id: string) {
    this.workflowId = id;
  }

  initial(stateId: string): this {
    this.initialState = stateId;
    return this;
  }

  action(id: string, def: ActionStateInput): this {
    const params =
      def.params !== undefined
        ? (sanitizeValue(def.params, `state "${id}".params`) as Record<string, unknown>)
        : undefined;
    return this.addState({
      kind: 'action',
      id,
      action: def.action,
      params,
      assign: def.assign,
      maxLoops: def.maxLoops,
      transitions: def.transitions,
    });
  }

  waitEvent(id: string, def: WaitEventStateInput): this {
    return this.addState({
      kind: 'wait_event',
      id,
      event: def.event,
      timeoutMs: def.timeoutMs,
      timeoutTarget: def.timeoutTarget,
      maxLoops: def.maxLoops,
      transitions: def.transitions,
    });
  }

  delay(id: string, def: DelayStateInput): this {
    return this.addState({
      kind: 'delay',
      id,
      durationMs: def.durationMs,
      target: def.target,
      maxLoops: def.maxLoops,
    });
  }

  branch(id: string, def: BranchStateInput): this {
    return this.addState({
      kind: 'branch',
      id,
      maxLoops: def.maxLoops,
      transitions: def.transitions,
    });
  }

  terminal(id: string, outcome: TerminalOutcome = 'completed'): this {
    return this.addState({
      kind: 'terminal',
      id,
      outcome,
    });
  }

  build(): WorkflowIR {
    if (this.initialState === null) {
      throw new WorkflowError('VALIDATION_ERROR', `Workflow "${this.workflowId}" has no initial state`);
    }
    return validateWorkflow({
      version: 1,
      id: this.workflowId,
      initial: this.initialState,
      states: this.states,
    });
  }

  private addState(node: StateNode): this {
    assertSafePropertyKey(node.id, 'workflow.states');
    if (Object.hasOwn(this.states, node.id)) {
      throw new WorkflowError('VALIDATION_ERROR', `Duplicate state "${node.id}" in workflow "${this.workflowId}"`);
    }
    if (this.initialState === null) {
      this.initialState = node.id;
    }
    this.states[node.id] = node;
    return this;
  }
}

export function workflow(id: string): WorkflowBuilder {
  return new WorkflowBuilder(id);
}
