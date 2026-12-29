import assert from 'node:assert/strict';
import test from 'node:test';

import { AgentAwakeService } from './agent-awake.ts';

function fakePowerSaveBlocker() {
  let nextId = 1;
  const active = new Map();
  const events = [];
  return {
    events,
    active,
    start(type) {
      const id = nextId++;
      active.set(id, type);
      events.push({ action: 'start', id, type });
      return id;
    },
    stop(id) {
      active.delete(id);
      events.push({ action: 'stop', id });
    },
    isStarted(id) {
      return active.has(id);
    },
  };
}

test('AgentAwakeService acquires prevent-app-suspension while working and stops when idle', () => {
  const blocker = fakePowerSaveBlocker();
  const awake = new AgentAwakeService(blocker);

  assert.equal(awake.active, false);
  awake.onSnapshot({ sessionId: 's1', busy: true });
  assert.equal(awake.active, true);
  assert.deepEqual(blocker.events, [{ action: 'start', id: 1, type: 'prevent-app-suspension' }]);

  // Repeated active snapshots reuse the same blocker instead of leaking handles.
  awake.onSnapshot({ sessionId: 's1', commandBusy: true });
  assert.equal(blocker.events.length, 1);

  // Idle stops the blocker.
  awake.onSnapshot({ sessionId: 's1', busy: false, commandBusy: false });
  assert.equal(awake.active, false);
  assert.deepEqual(blocker.events, [
    { action: 'start', id: 1, type: 'prevent-app-suspension' },
    { action: 'stop', id: 1 },
  ]);
  awake.dispose();
});

test('AgentAwakeService keeps awake for background shell jobs and respects setEnabled toggle', () => {
  const blocker = fakePowerSaveBlocker();
  const awake = new AgentAwakeService(blocker);

  awake.onSnapshot({ sessionId: 's1', busy: false, hostShellJobs: { count: 2 } });
  assert.equal(awake.active, true);

  awake.setEnabled(false);
  assert.equal(awake.active, false);

  awake.setEnabled(true);
  assert.equal(awake.active, true);
  awake.dispose();
  assert.equal(awake.active, false);
});

test('AgentAwakeService re-acquires blocker on system resume and releases stale work after 2 hours', () => {
  let clock = 1_000;
  const blocker = fakePowerSaveBlocker();
  const awake = new AgentAwakeService(blocker, () => clock);

  awake.onSnapshot({ sessionId: 's1', thinking: true });
  assert.equal(awake.active, true);

  // Simulate OS dropping the blocker across sleep/resume.
  blocker.active.clear();
  assert.equal(awake.active, false);
  awake.reevaluate();
  assert.equal(awake.active, true);

  // Advance past the 2-hour staleness window without fresh work signals.
  clock += 2 * 60 * 60 * 1000 + 1;
  awake.reevaluate();
  assert.equal(awake.active, false);
  awake.dispose();
});
