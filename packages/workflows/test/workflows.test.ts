import assert from 'node:assert/strict';
import test from 'node:test';

import {
  deserializeSnapshot,
  evaluateExpr,
  evaluateExprAst,
  MAX_DURATION_MS,
  MAX_EVAL_STEPS,
  MAX_EXPR_BYTES,
  MAX_EXPR_DEPTH,
  MAX_EXPR_TOKENS,
  MAX_SNAPSHOT_INSTANCES,
  MAX_STATES,
  MAX_STEP_LOOPS,
  MAX_TEMPLATE_OUTPUT_BYTES,
  MAX_TRANSITIONS_PER_STATE,
  MAX_TRANSITIONS_PER_TICK,
  MAX_YAML_BYTES,
  parseExpr,
  parseWorkflow,
  parseWorkflowJson,
  parseWorkflowYaml,
  renderTemplate,
  serializeSnapshot,
  validateWorkflow,
  workflow,
  WorkflowEngine,
  WorkflowError,
  type ExprNode,
} from '../src/index.js';

function assertWorkflowError(fn: () => unknown, expectedCode: WorkflowError['code']): void {
  assert.throws(fn, (err: unknown) => {
    assert.ok(err instanceof WorkflowError, `Expected WorkflowError, got ${String(err)}`);
    assert.equal(err.code, expectedCode, `Expected code ${expectedCode}, got ${err.code}: ${err.message}`);
    return true;
  });
}

async function assertWorkflowRejects(fn: () => Promise<unknown>, expectedCode: WorkflowError['code']): Promise<void> {
  await assert.rejects(fn, (err: unknown) => {
    assert.ok(err instanceof WorkflowError, `Expected WorkflowError, got ${String(err)}`);
    assert.equal(err.code, expectedCode, `Expected code ${expectedCode}, got ${err.code}: ${err.message}`);
    return true;
  });
}

test('TS DSL, declarative YAML, and JSON produce validated equivalent workflows', () => {
  const fromDsl = workflow('review-pipeline')
    .action('prepare', {
      action: 'fetch_diff',
      params: { repo: '{{ ctx.repo }}' },
      assign: { summary: 'result.summary', retries: '0' },
      transitions: [{ target: 'await_approval' }],
    })
    .waitEvent('await_approval', {
      event: 'approval',
      timeoutMs: 60_000,
      timeoutTarget: 'timed_out',
      transitions: [
        { target: 'merge', when: 'event.payload.approved == true' },
        { target: 'rejected', when: 'event.payload.approved == false' },
      ],
    })
    .delay('merge', { durationMs: 5_000, target: 'done' })
    .terminal('done', 'completed')
    .terminal('rejected', 'cancelled')
    .terminal('timed_out', 'failed')
    .build();

  const yamlSource = `
# Review pipeline workflow
version: 1
id: review-pipeline
initial: prepare
states:
  prepare:
    kind: action
    action: fetch_diff
    params:
      repo: "{{ ctx.repo }}"
    assign:
      summary: "result.summary"
      retries: "0"
    transitions:
      - target: await_approval
  await_approval:
    kind: wait_event
    event: approval
    timeoutMs: 60000
    timeoutTarget: timed_out
    transitions:
      - target: merge
        when: "event.payload.approved == true"
      - target: rejected
        when: "event.payload.approved == false"
  merge:
    kind: delay
    durationMs: 5000
    target: done
  done:
    kind: terminal
    outcome: completed
  rejected:
    kind: terminal
    outcome: cancelled
  timed_out:
    kind: terminal
    outcome: failed
`;

  const fromYaml = parseWorkflowYaml(yamlSource);
  const fromJson = parseWorkflowJson(JSON.stringify(fromDsl));
  const fromAuto = parseWorkflow(yamlSource);

  assert.equal(fromYaml.id, fromDsl.id);
  assert.equal(fromYaml.initial, fromDsl.initial);
  assert.deepEqual(Object.keys(fromYaml.states).sort(), Object.keys(fromDsl.states).sort());
  assert.equal(fromJson.id, fromDsl.id);
  assert.equal(fromAuto.id, fromDsl.id);
});

test('3-color DFS enforces bounded cycles and catches unbounded shortcut cycles', () => {
  // Valid bounded retry cycle.
  const bounded = workflow('bounded-retry')
    .branch('retry_gate', {
      maxLoops: 3,
      transitions: [
        { target: 'done', when: 'ctx.ok == true' },
        { target: 'retry_gate', assign: { tries: 'ctx.tries + 1' } },
      ],
    })
    .terminal('done', 'completed')
    .build();
  assert.equal(bounded.id, 'bounded-retry');

  // Unbounded self-loop rejected.
  assertWorkflowError(() => {
    workflow('unbounded-self')
      .branch('spin', { transitions: [{ target: 'spin' }] })
      .build();
  }, 'UNBOUNDED_CYCLE');

  // Tricky multi-cycle graph: A -> B(maxLoops: 2) -> C -> A is bounded,
  // but shortcut A -> C creates an unbounded A -> C -> A cycle!
  assertWorkflowError(() => {
    workflow('shortcut-cycle')
      .branch('A', {
        transitions: [
          { target: 'B', when: 'ctx.flag == true' },
          { target: 'C' },
        ],
      })
      .branch('B', { maxLoops: 2, transitions: [{ target: 'C' }] })
      .branch('C', { transitions: [{ target: 'A' }] })
      .build();
  }, 'UNBOUNDED_CYCLE');

  // maxLoops < 1 or > MAX_STEP_LOOPS rejected.
  assertWorkflowError(() => {
    workflow('zero-loops')
      .branch('loop', { maxLoops: 0, transitions: [{ target: 'loop' }] })
      .build();
  }, 'VALIDATION_ERROR');

  assertWorkflowError(() => {
    workflow('too-many-loops')
      .branch('loop', { maxLoops: MAX_STEP_LOOPS + 1, transitions: [{ target: 'loop' }] })
      .build();
  }, 'VALIDATION_ERROR');
});

test('expression evaluator defeats Billion Laughs shared DAG via MAX_EVAL_STEPS', () => {
  // Build a shared-node DAG of depth 25 (26 unique objects, 2^25 = 33.5M virtual nodes).
  let node: ExprNode = { kind: 'literal', value: 1 };
  for (let i = 0; i < 25; i += 1) {
    node = { kind: 'binary', op: '+', left: node, right: node };
  }

  const started = Date.now();
  assertWorkflowError(() => evaluateExprAst(node, {}), 'LIMIT_EXCEEDED');
  const elapsedMs = Date.now() - started;
  assert.ok(elapsedMs < 500, `Billion Laughs DAG halted slowly (${elapsedMs} ms)`);
  assert.equal(MAX_EVAL_STEPS, 1_000);
});

test('YAML anchors/aliases bomb is rejected fail-closed', () => {
  const billionLaughsYaml = `
version: 1
id: bomb
initial: done
states:
  done:
    kind: terminal
    outcome: completed
    a: &a ["lol", "lol", "lol", "lol"]
    b: &b [*a, *a, *a, *a]
`;
  assertWorkflowError(() => parseWorkflowYaml(billionLaughsYaml), 'PARSE_ERROR');
});

test('prototype pollution is blocked across expressions, JSON, YAML, and snapshots', () => {
  const scope = { ctx: { name: 'safe', items: ['a', 'b'] } };

  // Inherited Object.prototype methods return undefined (Object.hasOwn enforced).
  assert.equal(evaluateExpr('ctx.toString', scope), undefined);
  assert.equal(evaluateExpr('ctx.valueOf', scope), undefined);

  // Direct and dynamic forbidden keys fail closed.
  assertWorkflowError(() => parseExpr('ctx.__proto__'), 'PROTOTYPE_POLLUTION');
  assertWorkflowError(() => parseExpr('ctx.constructor'), 'PROTOTYPE_POLLUTION');
  assertWorkflowError(() => parseExpr('ctx.prototype'), 'PROTOTYPE_POLLUTION');
  assertWorkflowError(() => evaluateExpr('ctx["__proto__"]', scope), 'PROTOTYPE_POLLUTION');
  assertWorkflowError(() => evaluateExpr('ctx["constructor"]', scope), 'PROTOTYPE_POLLUTION');
  assertWorkflowError(() => evaluateExpr('ctx["proto" + "type"]', scope), 'PROTOTYPE_POLLUTION');

  // JSON with __proto__ fails closed and never pollutes Object.prototype.
  const hostileJson =
    '{"version":1,"id":"p","initial":"done","states":{"done":{"kind":"terminal","outcome":"completed"}},"__proto__":{"polluted":true}}';
  assertWorkflowError(() => parseWorkflowJson(hostileJson), 'PROTOTYPE_POLLUTION');
  assert.equal(({} as Record<string, unknown>).polluted, undefined);

  // YAML with __proto__ fails closed.
  const hostileYaml = `
version: 1
id: p
initial: done
states:
  done:
    kind: terminal
    outcome: completed
  __proto__:
    kind: terminal
    outcome: completed
`;
  assertWorkflowError(() => parseWorkflowYaml(hostileYaml), 'PROTOTYPE_POLLUTION');

  // Snapshot with __proto__ fails closed.
  const hostileSnapshot =
    '{"schemaVersion":1,"instances":[{"subjectKey":"s1","workflowId":"w","workflowVersion":1,"currentState":"done","status":"completed","context":{"__proto__":{"x":1}},"loopCounts":{},"wakeAtMs":null,"waitingForEvent":null,"error":null,"createdAtMs":0,"updatedAtMs":0,"history":[]}]}';
  assertWorkflowError(() => deserializeSnapshot(hostileSnapshot), 'PROTOTYPE_POLLUTION');
});

test('enforces byte, token, depth, state, transition, duration, and template output limits', () => {
  // MAX_EXPR_BYTES
  assertWorkflowError(() => parseExpr(`"${'a'.repeat(MAX_EXPR_BYTES + 1)}"`), 'LIMIT_EXCEEDED');

  // MAX_EXPR_TOKENS (each "1 + " is 2 tokens; 260 repetitions = 521 tokens > 512)
  const manyTokens = Array.from({ length: 260 }, () => '1').join(' + ');
  assertWorkflowError(() => parseExpr(manyTokens), 'LIMIT_EXCEEDED');
  assert.equal(MAX_EXPR_TOKENS, 512);

  // MAX_EXPR_DEPTH
  const tooDeep = '('.repeat(MAX_EXPR_DEPTH + 2) + '1' + ')'.repeat(MAX_EXPR_DEPTH + 2);
  assertWorkflowError(() => parseExpr(tooDeep), 'LIMIT_EXCEEDED');

  // MAX_TEMPLATE_OUTPUT_BYTES (64 KiB)
  const bigStr = 'x'.repeat(20_000);
  assertWorkflowError(
    () => renderTemplate('{{ a }}{{ a }}{{ a }}{{ a }}', { a: bigStr }),
    'LIMIT_EXCEEDED'
  );
  assert.equal(MAX_TEMPLATE_OUTPUT_BYTES, 64 * 1024);

  // MAX_YAML_BYTES (256 KiB)
  assertWorkflowError(() => parseWorkflowYaml('a'.repeat(MAX_YAML_BYTES + 1)), 'LIMIT_EXCEEDED');

  // MAX_STATES (128)
  const tooManyStates: Record<string, { kind: 'terminal'; id: string; outcome: 'completed' }> = {};
  for (let i = 0; i <= MAX_STATES; i += 1) {
    const id = `s${i}`;
    tooManyStates[id] = { kind: 'terminal', id, outcome: 'completed' };
  }
  assertWorkflowError(
    () => validateWorkflow({ version: 1, id: 'many', initial: 's0', states: tooManyStates }),
    'LIMIT_EXCEEDED'
  );

  // MAX_TRANSITIONS_PER_STATE (32)
  const tooManyTransitions = Array.from({ length: MAX_TRANSITIONS_PER_STATE + 1 }, () => ({ target: 'done' }));
  assertWorkflowError(() => {
    workflow('fanout')
      .branch('start', { transitions: tooManyTransitions })
      .terminal('done', 'completed')
      .build();
  }, 'LIMIT_EXCEEDED');

  // MAX_DURATION_MS (365 days)
  assertWorkflowError(() => {
    workflow('too-long')
      .delay('wait', { durationMs: MAX_DURATION_MS + 1, target: 'done' })
      .terminal('done', 'completed')
      .build();
  }, 'LIMIT_EXCEEDED');
});

test('durable engine executes subject-keyed workflows and survives snapshot serialization/restoration', async () => {
  const ir = workflow('deploy-flow')
    .action('build', {
      action: 'run_build',
      params: { tag: 'release-{{ ctx.version }}' },
      assign: { artifact: 'result.artifact' },
      transitions: [{ target: 'await_signoff' }],
    })
    .waitEvent('await_signoff', {
      event: 'signoff',
      timeoutMs: 30_000,
      timeoutTarget: 'expired',
      transitions: [
        {
          target: 'cooldown',
          when: 'event.payload.ok == true',
          assign: { approver: 'event.payload.by' },
        },
      ],
    })
    .delay('cooldown', { durationMs: 10_000, target: 'done' })
    .terminal('done', 'completed')
    .terminal('expired', 'failed')
    .build();

  const calls: Array<{ subject: string; tag: unknown }> = [];
  const handler = ({ subjectKey, params }: { subjectKey: string; params: Readonly<Record<string, unknown>> }) => {
    calls.push({ subject: subjectKey, tag: params.tag });
    return { artifact: `pkg-${String(params.tag)}.tgz` };
  };

  const engine = new WorkflowEngine({ workflows: [ir], actionHandler: handler });

  const s1 = await engine.start('deploy-flow', 'release:1', { version: '1.0' }, 1_000);
  const s2 = await engine.start('deploy-flow', 'release:2', { version: '2.0' }, 1_000);

  assert.equal(s1.status, 'waiting_event');
  assert.equal(s1.waitingForEvent, 'signoff');
  assert.equal(s1.context.artifact, 'pkg-release-1.0.tgz');
  assert.equal(s2.status, 'waiting_event');
  assert.deepEqual(calls, [
    { subject: 'release:1', tag: 'release-1.0' },
    { subject: 'release:2', tag: 'release-2.0' },
  ]);

  // Serialize entire engine state and restore into a brand-new WorkflowEngine instance.
  const serialized = serializeSnapshot(engine.exportSnapshot());
  const restored = WorkflowEngine.restore(deserializeSnapshot(serialized), {
    workflows: [ir],
    actionHandler: handler,
  });

  // release:1 receives approval -> enters 10s delay -> completes on tick.
  const afterEvent = await restored.sendEvent(
    'release:1',
    { name: 'signoff', payload: { ok: true, by: 'qa' } },
    5_000
  );
  assert.equal(afterEvent.status, 'waiting_delay');
  assert.equal(afterEvent.wakeAtMs, 15_000);
  assert.equal(afterEvent.context.approver, 'qa');

  const beforeWake = await restored.tick('release:1', 14_999);
  assert.equal(beforeWake.status, 'waiting_delay');

  const completed = await restored.tick('release:1', 15_000);
  assert.equal(completed.status, 'completed');
  assert.equal(completed.currentState, 'done');

  // release:2 times out at 31_000 ms (1_000 + 30_000).
  const timedOut = await restored.tick('release:2', 31_000);
  assert.equal(timedOut.status, 'failed');
  assert.equal(timedOut.currentState, 'expired');
});

test('runtime enforces per-state maxLoops and MAX_TRANSITIONS_PER_TICK fail-closed', async () => {
  // Exceeding maxLoops fails closed.
  const loopExceedIr = workflow('loop-exceed')
    .branch('step', {
      maxLoops: 3,
      transitions: [
        { target: 'done', when: 'ctx.n >= 10' },
        { target: 'step', assign: { n: 'ctx.n + 1' } },
      ],
    })
    .terminal('done', 'completed')
    .build();

  const engine1 = new WorkflowEngine({ workflows: [loopExceedIr] });
  await assertWorkflowRejects(() => engine1.start('loop-exceed', 'sub:loop', { n: 0 }, 100), 'LIMIT_EXCEEDED');
  assert.equal(engine1.getInstance('sub:loop')?.status, 'failed');

  // Valid bounded cycle with maxLoops=80 still halts at MAX_TRANSITIONS_PER_TICK (64).
  const tickCapIr = workflow('tick-cap')
    .branch('hop', {
      maxLoops: 80,
      transitions: [
        { target: 'done', when: 'ctx.n >= 75' },
        { target: 'hop', assign: { n: 'ctx.n + 1' } },
      ],
    })
    .terminal('done', 'completed')
    .build();

  assert.equal(MAX_TRANSITIONS_PER_TICK, 64);
  const engine2 = new WorkflowEngine({ workflows: [tickCapIr] });
  await assertWorkflowRejects(() => engine2.start('tick-cap', 'sub:tick', { n: 0 }, 100), 'LIMIT_EXCEEDED');
  assert.equal(engine2.getInstance('sub:tick')?.status, 'failed');
});

test('expression parser enforces depth on binary chains, validates builtins statically, and handles quoted }} in templates', () => {
  // Left-associative binary chain exceeding MAX_EXPR_DEPTH fails at parse time (consistent with evalNode).
  const deepChain = Array.from({ length: MAX_EXPR_DEPTH + 4 }, () => '1').join(' + ');
  assertWorkflowError(() => parseExpr(deepChain), 'LIMIT_EXCEEDED');

  // Chain right at MAX_EXPR_DEPTH parses AND evaluates cleanly.
  const maxValidChain = Array.from({ length: MAX_EXPR_DEPTH }, () => '1').join(' + ');
  assert.equal(evaluateExpr(maxValidChain, {}), MAX_EXPR_DEPTH);

  // Unknown functions and forbidden prototype keys in calls fail at parse time.
  assertWorkflowError(() => parseExpr('unknownHelper(1)'), 'EXPR_ERROR');
  assertWorkflowError(() => parseExpr('__proto__()'), 'PROTOTYPE_POLLUTION');
  assertWorkflowError(() => parseExpr('constructor()'), 'PROTOTYPE_POLLUTION');

  // Quoted "}}" inside template expressions is parsed cleanly without truncating.
  assert.equal(renderTemplate('val={{ "a}}b" }}!', {}), 'val=a}}b!');
  assert.equal(renderTemplate("val={{ 'x}}y' }}!", {}), 'val=x}}y!');

  // Action params with invalid templates fail during build/validation, not only at runtime.
  assertWorkflowError(() => {
    workflow('bad-param-template')
      .action('a', {
        action: 'notify',
        params: { msg: '{{ unknownFn(ctx.x) }}' },
        transitions: [{ target: 'done' }],
      })
      .terminal('done', 'completed')
      .build();
  }, 'EXPR_ERROR');
});

test('YAML parser handles same-indent sequences, multi-space dashes, nested sequences, and JSON-style flow mappings', () => {
  const trickyYaml = `
version: 1
id: tricky-yaml
initial: step1
states:
  step1:
    kind: action
    action: run
    params:
      flowObj: {"a":1,"b":2}
      matrix:
        - - 1
          - 2
        - - 3
    transitions:
    -   target: done
        when: "true"
  done:
    kind: terminal
    outcome: completed
`;
  const ir = parseWorkflowYaml(trickyYaml);
  assert.equal(ir.id, 'tricky-yaml');
  const step1 = ir.states.step1;
  assert.equal(step1.kind, 'action');
  assert.deepEqual(step1.params?.flowObj, Object.assign(Object.create(null), { a: 1, b: 2 }));
  assert.deepEqual(step1.params?.matrix, [
    [1, 2],
    [3],
  ]);
  assert.equal(step1.transitions[0].target, 'done');

  // Empty element inside flow sequence fails closed.
  const emptyFlowItemYaml = `
version: 1
id: bad-flow
initial: done
states:
  done:
    kind: action
    action: run
    params:
      arr: [1, , 2]
    transitions: []
`;
  assertWorkflowError(() => parseWorkflowYaml(emptyFlowItemYaml), 'PARSE_ERROR');
});

test('restore rejects malformed snapshots with WorkflowError and isolates actionHandler context mutations', async () => {
  const ir = workflow('snap-guard')
    .action('run', {
      action: 'mutate_attempt',
      params: { label: '{{ ctx.label }}' },
      assign: { done: 'true' },
      transitions: [{ target: 'done' }],
    })
    .terminal('done', 'completed')
    .build();

  // Malformed snapshots must throw SNAPSHOT_ERROR, never raw TypeError.
  const baseSnap = {
    subjectKey: 's1',
    workflowId: 'snap-guard',
    workflowVersion: 1 as const,
    currentState: 'done',
    status: 'completed' as const,
    context: {},
    loopCounts: {},
    wakeAtMs: null,
    waitingForEvent: null,
    error: null,
    createdAtMs: 10,
    updatedAtMs: 10,
    history: [],
  };

  assertWorkflowError(
    () =>
      WorkflowEngine.restore(
        {
          schemaVersion: 1,
          instances: [{ ...baseSnap, loopCounts: null as unknown as Record<string, number> }],
        },
        { workflows: [ir] }
      ),
    'SNAPSHOT_ERROR'
  );

  assertWorkflowError(
    () =>
      WorkflowEngine.restore(
        {
          schemaVersion: 1,
          instances: [{ ...baseSnap, context: 'not-an-object' as unknown as Record<string, unknown> }],
        },
        { workflows: [ir] }
      ),
    'SNAPSHOT_ERROR'
  );

  assertWorkflowError(
    () =>
      WorkflowEngine.restore(
        {
          schemaVersion: 1,
          instances: [baseSnap, baseSnap],
        },
        { workflows: [ir] }
      ),
    'SNAPSHOT_ERROR'
  );

  assertWorkflowError(
    () =>
      WorkflowEngine.restore(
        {
          schemaVersion: 1,
          instances: [{ ...baseSnap, status: 'waiting_delay', wakeAtMs: null }],
        },
        { workflows: [ir] }
      ),
    'SNAPSHOT_ERROR'
  );

  // Action handler mutating invocation.context must not corrupt durable instance context.
  const engine = new WorkflowEngine({
    workflows: [ir],
    actionHandler: (inv) => {
      (inv.context as Record<string, unknown>).tampered = 'bad';
      return { ok: true };
    },
  });
  const finished = await engine.start('snap-guard', 'sub:iso', { label: 'ok' }, 100);
  assert.equal(finished.status, 'completed');
  assert.equal(finished.context.tampered, undefined);

  // Runtime template overflow during drive transitions instance to failed (never wedged in running).
  const overflowIr = workflow('overflow-fail')
    .action('boom', {
      action: 'noop',
      params: { huge: '{{ ctx.big }}{{ ctx.big }}{{ ctx.big }}{{ ctx.big }}' },
      transitions: [{ target: 'done' }],
    })
    .terminal('done', 'completed')
    .build();
  const engineOverflow = new WorkflowEngine({ workflows: [overflowIr], actionHandler: () => null });
  await assertWorkflowRejects(
    () => engineOverflow.start('overflow-fail', 'sub:big', { big: 'x'.repeat(20_000) }, 100),
    'LIMIT_EXCEEDED'
  );
  assert.equal(engineOverflow.getInstance('sub:big')?.status, 'failed');
});

test('async actionHandler races: cancel before resolve/reject, concurrent tick guard, and restore instance cap', async () => {
  const ir = workflow('async-race')
    .action('run', {
      action: 'slow_op',
      assign: { output: 'result.value' },
      transitions: [{ target: 'cooldown' }],
    })
    .delay('cooldown', { durationMs: 1_000, target: 'done' })
    .terminal('done', 'completed')
    .build();

  // 1) cancel() while actionHandler is pending, then resolve -> stays cancelled with untouched state/context/history/updatedAtMs.
  let resolveCancelled!: (value: unknown) => void;
  const engineCancelResolve = new WorkflowEngine({
    workflows: [ir],
    actionHandler: () =>
      new Promise((resolve) => {
        resolveCancelled = resolve;
      }),
  });
  const pendingResolve = engineCancelResolve.start('async-race', 'sub:cancel-resolve', { initial: true }, 100);
  const cancelledSnap = engineCancelResolve.cancel('sub:cancel-resolve', 250);
  assert.equal(cancelledSnap.status, 'cancelled');
  assert.equal(cancelledSnap.updatedAtMs, 250);

  resolveCancelled({ value: 'should-not-apply' });
  const settledAfterResolve = await pendingResolve;
  assert.equal(settledAfterResolve.status, 'cancelled');
  assert.equal(settledAfterResolve.currentState, 'run');
  assert.deepEqual(settledAfterResolve.context, { initial: true });
  assert.deepEqual(settledAfterResolve.history, []);
  assert.equal(settledAfterResolve.updatedAtMs, 250);
  assert.equal(settledAfterResolve.error, null);

  // 2) cancel() while actionHandler is pending, then reject -> stays cancelled (never overwritten to failed).
  let rejectCancelled!: (err: unknown) => void;
  const engineCancelReject = new WorkflowEngine({
    workflows: [ir],
    actionHandler: () =>
      new Promise((_resolve, reject) => {
        rejectCancelled = reject;
      }),
  });
  const pendingReject = engineCancelReject.start('async-race', 'sub:cancel-reject', { initial: true }, 100);
  engineCancelReject.cancel('sub:cancel-reject', 300);
  rejectCancelled(new Error('upstream aborted'));
  await assert.rejects(pendingReject, /upstream aborted/);

  const afterReject = engineCancelReject.getInstance('sub:cancel-reject');
  assert.equal(afterReject?.status, 'cancelled');
  assert.equal(afterReject?.currentState, 'run');
  assert.deepEqual(afterReject?.context, { initial: true });
  assert.deepEqual(afterReject?.history, []);
  assert.equal(afterReject?.updatedAtMs, 300);
  assert.equal(afterReject?.error, null);

  // 3) tick() and sendEvent() while actionHandler is in flight must not re-enter drive() or duplicate action execution.
  let resolveInFlight!: (value: unknown) => void;
  let invocations = 0;
  const engineConcurrent = new WorkflowEngine({
    workflows: [ir],
    actionHandler: () => {
      invocations += 1;
      return new Promise((resolve) => {
        resolveInFlight = resolve;
      });
    },
  });
  const pendingRun = engineConcurrent.start('async-race', 'sub:in-flight', {}, 100);
  assert.equal(invocations, 1);

  const midTick = await engineConcurrent.tick('sub:in-flight', 150);
  assert.equal(midTick.status, 'running');
  assert.equal(invocations, 1);

  await assertWorkflowRejects(
    () => engineConcurrent.sendEvent('sub:in-flight', { name: 'noop' }, 160),
    'RUNTIME_ERROR'
  );
  assert.equal(invocations, 1);

  resolveInFlight({ value: 'ok' });
  const afterRun = await pendingRun;
  assert.equal(afterRun.status, 'waiting_delay');
  assert.equal(afterRun.context.output, 'ok');
  assert.equal(invocations, 1);

  // Once drive() releases activeSubjects in finally, subsequent tick() advances normally.
  const completed = await engineConcurrent.tick('sub:in-flight', 1_100);
  assert.equal(completed.status, 'completed');
  assert.equal(completed.currentState, 'done');

  // 4) Direct in-memory WorkflowEngine.restore() enforces MAX_SNAPSHOT_INSTANCES fail-closed.
  const makeCompletedSnap = (subjectKey: string) => ({
    subjectKey,
    workflowId: 'async-race',
    workflowVersion: 1 as const,
    currentState: 'done',
    status: 'completed' as const,
    context: {},
    loopCounts: {},
    wakeAtMs: null,
    waitingForEvent: null,
    error: null,
    createdAtMs: 0,
    updatedAtMs: 0,
    history: [],
  });

  const tooManyInstances = Array.from({ length: MAX_SNAPSHOT_INSTANCES + 1 }, (_, i) =>
    makeCompletedSnap(`s:${i}`)
  );
  assertWorkflowError(
    () =>
      WorkflowEngine.restore(
        { schemaVersion: 1, instances: tooManyInstances },
        { workflows: [ir] }
      ),
    'LIMIT_EXCEEDED'
  );

  // 5) deserializeSnapshot() round-trips > 292 valid instances (not prematurely truncated by a
  // single 4,096-node budget) and fails closed with MAX_SNAPSHOT_INSTANCES on 1,025 real instances.
  const bulkEngine = new WorkflowEngine({ workflows: [ir], actionHandler: () => ({ value: 'ok' }) });
  const bulkIr = workflow('bulk-done').terminal('done', 'completed').build();
  bulkEngine.registerWorkflow(bulkIr);
  for (let i = 0; i < 320; i += 1) {
    await bulkEngine.start('bulk-done', `bulk:${i}`, {}, 10);
  }
  const bulkRaw = serializeSnapshot(bulkEngine.exportSnapshot());
  const bulkDeserialized = deserializeSnapshot(bulkRaw);
  assert.equal(bulkDeserialized.instances.length, 320);
  const bulkRestored = WorkflowEngine.restore(bulkDeserialized, { workflows: [ir, bulkIr] });
  assert.equal(bulkRestored.listInstances().length, 320);

  const oversizedJson = JSON.stringify({ schemaVersion: 1, instances: tooManyInstances });
  assert.throws(
    () => deserializeSnapshot(oversizedJson),
    (err: unknown) => {
      assert.ok(err instanceof WorkflowError);
      assert.equal(err.code, 'LIMIT_EXCEEDED');
      assert.match(err.message, /MAX_SNAPSHOT_INSTANCES/);
      return true;
    }
  );

  // Root-level prototype pollution in snapshot JSON still fails closed.
  assertWorkflowError(
    () => deserializeSnapshot('{"schemaVersion":1,"instances":[],"__proto__":{"polluted":true}}'),
    'PROTOTYPE_POLLUTION'
  );

  // 6) Direct restore() rejects unbounded or unknown loopCounts keys fail-closed.
  const tooManyLoopKeys: Record<string, number> = {};
  for (let i = 0; i <= MAX_STATES; i += 1) {
    tooManyLoopKeys[`k${i}`] = 1;
  }
  assertWorkflowError(
    () =>
      WorkflowEngine.restore(
        { schemaVersion: 1, instances: [{ ...makeCompletedSnap('s:loops'), loopCounts: tooManyLoopKeys }] },
        { workflows: [ir] }
      ),
    'LIMIT_EXCEEDED'
  );
  assertWorkflowError(
    () =>
      WorkflowEngine.restore(
        { schemaVersion: 1, instances: [{ ...makeCompletedSnap('s:unknown-loop'), loopCounts: { bogus: 1 } }] },
        { workflows: [ir] }
      ),
    'SNAPSHOT_ERROR'
  );
});
