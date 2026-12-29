import assert from 'node:assert/strict';
import { EventEmitter } from 'node:events';
import { createServer } from 'node:net';
import test from 'node:test';

import { ensureCore } from '../../../../../packages/protocol-client/src/launch/ensure-core.mjs';
import { resolveLocalCore } from './local-core.ts';
import {
  isProcessAlive,
  probeCoreControl,
  probeTcpLoopback,
  verifyServingCoreDiscovery,
  wrapDiscoveryWithStalePidGuard,
} from './stale-pid.ts';

test('isProcessAlive detects current process and rejects invalid PIDs', () => {
  assert.equal(isProcessAlive(process.pid), true);
  assert.equal(isProcessAlive(0), false);
  assert.equal(isProcessAlive(-5), false);
  assert.equal(isProcessAlive(1.5), false);
});

test('verifyServingCoreDiscovery detects dead PIDs and reused PIDs whose control probe fails or mismatches', async () => {
  const base = {
    state: 'serving',
    pid: 4242,
    rpcPort: 5000,
    controlPort: 5001,
    token: 'secret-token',
  };

  // Dead PID
  const dead = await verifyServingCoreDiscovery(base, {
    processRuns: () => false,
  });
  assert.deepEqual(dead, { valid: false, reason: 'pid-dead' });

  // Live PID reused by unrelated process: control port refuses / unreachable
  const refused = await verifyServingCoreDiscovery(base, {
    processRuns: () => true,
    fetchImpl: async () => {
      throw new Error('ECONNREFUSED');
    },
  });
  assert.deepEqual(refused, { valid: false, reason: 'pid-reused-control-failed' });

  // Live PID reused where another server answers 401 unauthorized
  const unauthorized = await verifyServingCoreDiscovery(base, {
    processRuns: () => true,
    fetchImpl: async () => ({ ok: false, status: 401, json: async () => ({}) }),
  });
  assert.deepEqual(unauthorized, { valid: false, reason: 'pid-reused-control-failed' });

  // Control server responds with a different PID
  const mismatch = await verifyServingCoreDiscovery(base, {
    processRuns: () => true,
    fetchImpl: async () => ({ ok: true, status: 200, json: async () => ({ pid: 9999, stalledMs: 0 }) }),
  });
  assert.deepEqual(mismatch, { valid: false, reason: 'pid-reused-mismatch' });

  // Valid EasyHub core answers control endpoint with matching PID
  const valid = await verifyServingCoreDiscovery(base, {
    processRuns: () => true,
    fetchImpl: async () => ({ ok: true, status: 200, json: async () => ({ pid: 4242, stalledMs: 0 }) }),
  });
  assert.deepEqual(valid, { valid: true, reason: 'control-verified' });
});

test('verifyServingCoreDiscovery falls back to command line & TCP RPC probe when controlPort is absent', async () => {
  const noControl = {
    state: 'serving',
    pid: 7777,
    rpcPort: 6100,
    controlPort: null,
    token: null,
  };

  // Unrelated command line immediately fails closed
  const wrongCmd = await verifyServingCoreDiscovery(noControl, {
    processRuns: () => true,
    readCommandLine: async () => '/Applications/Browser.app/Contents/MacOS/Browser',
    probeTcp: async () => true,
  });
  assert.deepEqual(wrongCmd, { valid: false, reason: 'cmdline-mismatch' });

  // Matching command line + reachable RPC port succeeds
  const okCmd = await verifyServingCoreDiscovery(noControl, {
    processRuns: () => true,
    readCommandLine: async () => '/opt/easyhub/easyhubd serve',
    probeTcp: async () => true,
  });
  assert.deepEqual(okCmd, { valid: true, reason: 'rpc-verified' });

  // Unreachable RPC port fails
  const closedRpc = await verifyServingCoreDiscovery(noControl, {
    processRuns: () => true,
    probeTcp: async () => false,
  });
  assert.deepEqual(closedRpc, { valid: false, reason: 'pid-reused-rpc-unreachable' });
});

test('probeTcpLoopback detects live vs closed local ports cleanly', async (t) => {
  const server = createServer();
  await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
  const address = server.address();
  const port = typeof address === 'object' && address ? address.port : 0;
  t.after(() => server.close());

  assert.equal(await probeTcpLoopback(port, 500), true);
  await new Promise((resolve) => server.close(resolve));
  assert.equal(await probeTcpLoopback(port, 500), false);
});

test('probeCoreControl returns unreachable when controlPort or token is missing', async () => {
  assert.deepEqual(await probeCoreControl({ controlPort: null, token: 't', pid: 1 }), {
    alive: false,
    reason: 'control-unreachable',
  });
  assert.deepEqual(await probeCoreControl({ controlPort: 1234, token: null, pid: 1 }), {
    alive: false,
    reason: 'control-unreachable',
  });
});

test('wrapDiscoveryWithStalePidGuard turns a reused-PID serving record into absent so ensureCore launches a fresh core', async () => {
  let launches = 0;
  const staleEvents = [];
  const staleRecord = {
    state: 'serving',
    pid: process.pid, // alive OS PID, simulating an unrelated process reusing the old PID
    rpcPort: 41000,
    controlPort: 41001,
    token: 'stale-token',
    blocked: null,
    sessionPort: null,
    rebuild: null,
  };
  const freshRecord = {
    state: 'serving',
    pid: 88888,
    rpcPort: 42000,
    controlPort: 42001,
    token: 'fresh-token',
    blocked: null,
    sessionPort: null,
    rebuild: null,
  };

  let current = staleRecord;
  const guardedRead = wrapDiscoveryWithStalePidGuard(async () => current, {
    runtimeRoot: '/tmp/easyhub-stale-test',
    processRuns: () => true,
    fetchImpl: async (url) => {
      if (String(url).includes(':42001/')) {
        return { ok: true, status: 200, json: async () => ({ pid: 88888, stalledMs: 0 }) };
      }
      throw new Error('ECONNREFUSED');
    },
    onStaleDetected: (disc, result) => staleEvents.push({ pid: disc.pid, reason: result.reason }),
  });

  const served = await ensureCore({
    readDiscovery: guardedRead,
    launch: async () => {
      launches += 1;
      current = freshRecord;
      return { snapshot: () => ({ pid: 88888, exitedAt: null }), noteReady: () => {} };
    },
    runs: () => true,
    sleep: async () => {},
  });

  assert.equal(launches, 1, 'ensureCore should launch a fresh core when stale reused PID fails control probe');
  assert.equal(served.pid, 88888);
  assert.equal(staleEvents.length, 1);
  assert.equal(staleEvents[0].reason, 'pid-reused-control-failed');
});

test('resolveLocalCore wires verifyServing to launch a fresh core when a stale serving record is rejected', async () => {
  const child = Object.assign(new EventEmitter(), { pid: 5511, exitCode: null, signalCode: null, unref() {} });
  let spawned = 0;
  const stale = {
    state: 'serving',
    pid: 12345,
    rpcPort: 31000,
    controlPort: 31001,
    token: 'stale',
    blocked: null,
    sessionPort: null,
    rebuild: null,
  };
  const fresh = {
    state: 'serving',
    pid: 5511,
    rpcPort: 32000,
    controlPort: 32001,
    token: 'fresh',
    blocked: null,
    sessionPort: null,
    rebuild: null,
  };
  let discovery = stale;
  const resolve = resolveLocalCore({
    runtimeRoot: '/tmp/unused-stale-test',
    bin: 'easyhubd',
    environmentReady: async () => {},
    readDiscovery: async () => discovery,
    verifyServing: async (candidate) => ({
      valid: candidate.token === 'fresh',
      reason: candidate.token === 'fresh' ? 'control-verified' : 'pid-reused-control-failed',
    }),
    spawnImpl: () => {
      spawned += 1;
      queueMicrotask(() => {
        discovery = fresh;
        child.emit('spawn');
      });
      return child;
    },
    ensure: async ({ readDiscovery, launch }) => {
      await assert.rejects(readDiscovery(), (error) => error.name === 'CoreDiscoveryError' && error.code === 'absent');
      await launch({ log() {} });
      const next = await readDiscovery();
      assert.equal(next.pid, 5511);
      throw new Error('verified-fresh-launch');
    },
  });

  await assert.rejects(resolve(), /verified-fresh-launch/);
  assert.equal(spawned, 1);
});
