import assert from 'node:assert/strict';
import { EventEmitter } from 'node:events';
import test from 'node:test';

import { PersistentImageWorker } from './image-worker.ts';

function createFakeWorker(handler) {
  const emitter = new EventEmitter();
  let killed = false;
  return {
    get killed() {
      return killed;
    },
    emitExit(code = 1, signal = null) {
      emitter.emit('exit', code, signal);
    },
    emitError(error) {
      emitter.emit('error', error);
    },
    send(message) {
      if (killed) return false;
      queueMicrotask(() => {
        if (killed) return;
        handler(message, (reply) => {
          if (!killed) emitter.emit('message', reply);
        });
      });
      return true;
    },
    kill() {
      killed = true;
    },
    on(event, listener) {
      emitter.on(event, listener);
    },
  };
}

test('PersistentImageWorker reuses a single long-lived worker across many calls', async () => {
  let spawns = 0;
  const worker = new PersistentImageWorker({
    spawnWorker: () => {
      spawns += 1;
      return createFakeWorker((req, reply) => {
        reply({ id: req.id, ok: true, result: { op: req.op, seq: req.payload } });
      });
    },
  });

  try {
    const results = await Promise.all(
      Array.from({ length: 25 }, (_, i) => worker.execute({ op: 'resize', payload: i }))
    );
    assert.equal(spawns, 1, 'must reuse one persistent worker instead of spawning per image call');
    assert.equal(worker.totalSpawns, 1);
    assert.equal(results.length, 25);
    assert.deepEqual(results[0], { op: 'resize', seq: 0 });
    assert.deepEqual(results[24], { op: 'resize', seq: 24 });
  } finally {
    worker.dispose();
  }
});

test('PersistentImageWorker enforces bounded request queue limit fail-closed', async () => {
  let releaseFirst;
  const worker = new PersistentImageWorker({
    maxQueueSize: 2,
    spawnWorker: () =>
      createFakeWorker((req, reply) => {
        if (req.payload === 'hold') {
          releaseFirst = () => reply({ id: req.id, ok: true, result: 'held' });
          return;
        }
        reply({ id: req.id, ok: true, result: req.payload });
      }),
  });

  try {
    // 1 active + 2 queued = capacity reached
    const first = worker.execute({ op: 'resize', payload: 'hold' });
    const q1 = worker.execute({ op: 'resize', payload: 'q1' });
    const q2 = worker.execute({ op: 'resize', payload: 'q2' });

    await assert.rejects(worker.execute({ op: 'resize', payload: 'overflow' }), /queue limit \(2\) exceeded/);

    releaseFirst();
    assert.deepEqual(await Promise.all([first, q1, q2]), ['held', 'q1', 'q2']);
  } finally {
    worker.dispose();
  }
});

test('PersistentImageWorker times out a hung request, recycles the worker, and serves subsequent requests', async () => {
  let spawns = 0;
  const handles = [];
  const worker = new PersistentImageWorker({
    requestTimeoutMs: 30,
    spawnWorker: () => {
      spawns += 1;
      const handle = createFakeWorker((req, reply) => {
        if (req.payload === 'hang') return; // never replies
        reply({ id: req.id, ok: true, result: `ok:${req.payload}` });
      });
      handles.push(handle);
      return handle;
    },
  });

  try {
    const hung = worker.execute({ op: 'resize', payload: 'hang' });
    const after = worker.execute({ op: 'resize', payload: 'next' });

    await assert.rejects(hung, /timed out after 30ms/);
    assert.equal(handles[0].killed, true, 'timed-out worker must be terminated');
    assert.equal(await after, 'ok:next');
    assert.equal(spawns, 2, 'worker should respawn cleanly after timeout');
  } finally {
    worker.dispose();
  }
});

test('PersistentImageWorker respawns cleanly after an unexpected crash and trips breaker on repeated crashes', async () => {
  let spawns = 0;
  const worker = new PersistentImageWorker({
    maxConsecutiveCrashes: 2,
    spawnWorker: () => {
      spawns += 1;
      const handle = createFakeWorker((req, reply) => {
        if (req.payload === 'crash') {
          handle.emitExit(139, 'SIGSEGV');
          return;
        }
        reply({ id: req.id, ok: true, result: `recovered:${req.payload}` });
      });
      return handle;
    },
  });

  try {
    const crashed = worker.execute({ op: 'resize', payload: 'crash' });
    const recovered = worker.execute({ op: 'resize', payload: 'good' });
    await assert.rejects(crashed, /exited unexpectedly/);
    assert.equal(await recovered, 'recovered:good');
    assert.equal(spawns, 2);

    // Consecutive crash circuit breaker prevents infinite respawn loop.
    const c1 = worker.execute({ op: 'resize', payload: 'crash' });
    const c2 = worker.execute({ op: 'resize', payload: 'crash' });
    const c3 = worker.execute({ op: 'resize', payload: 'never-run' });
    await assert.rejects(c1, /exited unexpectedly/);
    await assert.rejects(c2, /exited unexpectedly/);
    await assert.rejects(c3, /crashed 2 times consecutively/);
  } finally {
    worker.dispose();
  }
});

test('PersistentImageWorker.dispose rejects pending tasks, kills worker, and refuses new calls', async () => {
  let activeHandle;
  const worker = new PersistentImageWorker({
    spawnWorker: () => {
      activeHandle = createFakeWorker(() => {
        // leave in flight
      });
      return activeHandle;
    },
  });

  const pending = worker.execute({ op: 'resize', payload: 'in-flight' });
  worker.dispose();
  assert.equal(worker.isDisposed, true);
  assert.equal(activeHandle.killed, true);
  await assert.rejects(pending, /disposed/i);
  await assert.rejects(worker.execute({ op: 'ping', payload: null }), /disposed/i);
});

test('PersistentImageWorker runs real persistent Node child process across multiple ping/echo calls', async () => {
  const worker = new PersistentImageWorker({ requestTimeoutMs: 5_000 });
  try {
    const first = await worker.execute({ op: 'ping', payload: null });
    const second = await worker.execute({ op: 'ping', payload: null });
    const echoed = await worker.execute({ op: 'echo', payload: { w: 640, h: 480 } });
    assert.equal(typeof first.pid, 'number');
    assert.equal(first.pid, second.pid, 'subsequent requests must hit the same persistent child PID');
    assert.deepEqual(echoed, { w: 640, h: 480 });
    assert.equal(worker.totalSpawns, 1);
  } finally {
    worker.dispose();
  }
});
