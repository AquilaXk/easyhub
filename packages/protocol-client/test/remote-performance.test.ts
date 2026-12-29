import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';

import {
  classifyControlPriority,
  connect,
  MockNetwork,
  PriorityOutboundQueue,
  type StoreChange,
} from '../src/index.ts';

const options = JSON.parse(readFileSync(new URL('../conformance/options.json', import.meta.url), 'utf8'));
const tick = () => new Promise<void>((r) => setImmediate(r));

async function setup() {
  const net = new MockNetwork();
  const connecting = connect({
    target: { id: 'local' },
    connector: net,
    clientInfo: options.clientInfo,
    capabilities: options.capabilities,
    clock: { sleep: () => Promise.resolve() },
    random: () => 0,
  });
  const conn = await net.accept();
  const init = JSON.parse(await conn.nextSent());
  conn.serverSend({
    id: init.id,
    result: {
      ...options.initializeResult,
      serverInstanceId: 's1',
      limits: { ...options.initializeResult.limits, maxBlobPageBytes: 4 },
    },
  });
  await conn.nextSent();
  const client = await connecting;
  return { net, conn, client };
}

test('coalesces missed list-row section updates on reconnect replay before live updates', async () => {
  const { net, conn, client } = await setup();
  const appSub = client.subscribeApp();
  const sub = JSON.parse(await conn.nextSent());
  conn.serverSend({ id: sub.id, result: { subscription: { id: 'as1', mode: 'snapshot', epoch: 'ae', startSeq: 1 } } });
  await appSub;
  conn.serverSend({
    method: 'app/snapshot',
    params: { sections: [{ section: 'notice', key: 'p1', revision: 1, value: { title: 'v1' } }] },
    feed: { id: 'app', epoch: 'ae', seq: 0 },
  });
  for (let i = 0; i < 5; i++) await tick();

  const seen: Array<{ key: string | null; value: unknown; live: boolean }> = [];
  client.store.subscribe((c: StoreChange) => {
    if (c.type === 'section' && c.section === 'notice') {
      seen.push({ key: c.key, value: client.store.section('notice', c.key)?.value, live: client.store.appLive() });
    }
  });

  // Disconnect and reconnect with 4 missed updates to the SAME row 'p1' plus 1 live update.
  conn.serverClose(1006);
  const again = await net.accept();
  const init2 = JSON.parse(await again.nextSent());
  again.serverSend({ id: init2.id, result: { ...options.initializeResult, serverInstanceId: 's1' } });
  await again.nextSent();
  const resume = JSON.parse(await again.nextSent());
  again.serverSend({
    id: resume.id,
    result: { subscription: { id: 'as2', mode: 'replay', epoch: 'ae', startSeq: 1, liveSeq: 5 } },
  });

  for (let seq = 1; seq <= 4; seq++) {
    again.serverSend({
      method: 'notice/updated',
      params: { section: 'notice', key: 'p1', revision: seq + 1, value: { title: `v${seq + 1}` } },
      feed: { id: 'app', epoch: 'ae', seq },
    });
  }
  again.serverSend({
    method: 'notice/updated',
    params: { section: 'notice', key: 'p2', revision: 1, value: { title: 'live' } },
    feed: { id: 'app', epoch: 'ae', seq: 5 },
  });
  for (let i = 0; i < 10; i++) await tick();

  // The 4 missed updates to 'p1' coalesced into ONE replay emission at revision 5, followed by live 'p2'.
  assert.deepEqual(seen, [
    { key: 'p1', value: { title: 'v5' }, live: false },
    { key: 'p2', value: { title: 'live' }, live: true },
  ]);
  await client.close();
});

test('prioritizes approvals, Stop, and typing control frames ahead of bulk transfers and prunes timeouts', () => {
  assert.equal(classifyControlPriority('thread/approval/answer'), 'high');
  assert.equal(classifyControlPriority('turn/interrupt'), 'high');
  assert.equal(classifyControlPriority('terminal/input'), 'high');
  assert.equal(classifyControlPriority(undefined, true), 'high');
  assert.equal(classifyControlPriority('blob/put'), 'bulk');
  assert.equal(classifyControlPriority('blob/read'), 'bulk');
  assert.equal(classifyControlPriority('thread/list'), 'normal');

  const cancelled: Array<{ id: string | number; reason: string }> = [];
  const queue = new PriorityOutboundQueue<string>();
  queue.enqueue({ id: 1, priority: 'bulk', payload: 'chunk-1' });
  queue.enqueue({
    id: 2,
    priority: 'normal',
    payload: 'list',
    deadlineMs: 100,
    onCancel: (r) => cancelled.push({ id: 2, reason: r }),
  });
  queue.enqueue({ id: 3, priority: 'high', payload: 'approval' });
  queue.enqueue({ id: 4, priority: 'high', payload: 'stop' });

  // High-priority control frames always dequeue first, and expired entries are pruned cleanly.
  assert.equal(queue.dequeue(150)?.payload, 'approval');
  assert.equal(queue.dequeue(150)?.payload, 'stop');
  assert.equal(queue.dequeue(150)?.payload, 'chunk-1');
  assert.equal(queue.dequeue(150), undefined);
  assert.deepEqual(cancelled, [{ id: 2, reason: 'timeout' }]);

  // Bounded capacity prunes expired entries before rejecting overflow fail-closed.
  const bounded = new PriorityOutboundQueue<string>(2);
  bounded.enqueue({ id: 'a', priority: 'normal', payload: 'p1', deadlineMs: 10 }, 0);
  bounded.enqueue({ id: 'b', priority: 'normal', payload: 'p2', deadlineMs: 100 }, 0);
  bounded.enqueue({ id: 'c', priority: 'high', payload: 'p3', deadlineMs: 100 }, 50);
  assert.equal(bounded.size, 2);
  assert.throws(() => bounded.enqueue({ id: 'd', priority: 'bulk', payload: 'p4' }, 50), /capacity \(2\) exceeded/);
});

test('timed-out control call clears cleanly and late response does not trigger protocol violation', async () => {
  const { conn, client } = await setup();
  let violation = false;
  client.on((e) => {
    if (e.type === 'protocolViolation') violation = true;
  });

  const callPromise = client.call('thread/list', {}, { timeoutMs: 25 });
  const req = JSON.parse(await conn.nextSent());
  await assert.rejects(callPromise, (err: { detail?: { kind?: string } }) => err.detail?.kind === 'requestTimeout');

  // Late response arrives after timeout: must be silently ignored, keeping the connection ready.
  conn.serverSend({ id: req.id, result: { threads: [] } });
  for (let i = 0; i < 5; i++) await tick();
  assert.equal(violation, false);
  assert.equal(client.status.state, 'ready');
  await client.close();
});

test('readBlobProgressive delivers first chunk immediately while remaining chunks stream in background', async () => {
  const { conn, client } = await setup();
  const data = new TextEncoder().encode('ABCDEFGHIJKL'); // 12 bytes, 3 pages of 4 bytes
  const firstSeen: Array<{ text: string; done: boolean }> = [];
  const allSeen: Array<{ text: string; offset: number; done: boolean }> = [];

  const reading = client.readBlobProgressive(
    { blob: { digest: 'sha256:test', bytes: data.length, mediaType: 'text/html' } },
    {
      onFirstChunk(chunk, info) {
        firstSeen.push({ text: new TextDecoder().decode(chunk), done: info.done });
      },
      onChunk(chunk, info) {
        allSeen.push({ text: new TextDecoder().decode(chunk), offset: info.offset, done: info.done });
      },
    }
  );

  // Page 1
  const req1 = JSON.parse(await conn.nextSent());
  conn.serverSend({ id: req1.id, result: { bytesB64: Buffer.from(data.subarray(0, 4)).toString('base64') } });
  for (let i = 0; i < 3; i++) await tick();
  // First chunk already delivered BEFORE pages 2 and 3 arrive!
  assert.deepEqual(firstSeen, [{ text: 'ABCD', done: false }]);

  // Page 2 & Page 3
  const req2 = JSON.parse(await conn.nextSent());
  conn.serverSend({ id: req2.id, result: { bytesB64: Buffer.from(data.subarray(4, 8)).toString('base64') } });
  const req3 = JSON.parse(await conn.nextSent());
  conn.serverSend({ id: req3.id, result: { bytesB64: Buffer.from(data.subarray(8, 12)).toString('base64') } });

  const full = await reading;
  assert.equal(new TextDecoder().decode(full), 'ABCDEFGHIJKL');
  assert.deepEqual(allSeen, [
    { text: 'ABCD', offset: 0, done: false },
    { text: 'EFGH', offset: 4, done: false },
    { text: 'IJKL', offset: 8, done: true },
  ]);
  await client.close();
});
