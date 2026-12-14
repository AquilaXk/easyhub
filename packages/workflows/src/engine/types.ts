export type InstanceStatus = 'running' | 'waiting_event' | 'waiting_delay' | 'completed' | 'failed' | 'cancelled';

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

export interface MutableInstance {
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
