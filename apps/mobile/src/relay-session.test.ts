import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import { connect, type TransportWriter } from '../../../packages/protocol-client/src/index.ts';
import {
  acceptRelayE2EEClientHello,
  createRelayE2EEChallenge,
  generateRelayE2EEServerIdentity,
  relayE2EEPairingMaterial,
  type RelayE2EEChannel,
} from '../../desktop/src/shared/remote-e2ee.ts';
import {
  RELAY_PAYLOAD_TOO_LARGE_CODE,
  readRelayPayloadRejection,
} from '../../desktop/src/shared/remote-payload-limit.ts';
import { createRelayConnector, type RelayConnectorDeps, type RelaySocket } from './relay-connector.ts';
import { RelaySession, type ConnectorState } from './relay-session.ts';

const conformanceOptions = JSON.parse(
  readFileSync(new URL('../../../packages/protocol-client/conformance/options.json', import.meta.url), 'utf8')
);

class RelayHoldingSocket implements RelaySocket {
  binaryType = 'arraybuffer';
  bufferedAmount = 0;
  onopen: (() => void) | null = null;
  onmessage: ((event: { data: unknown }) => void) | null = null;
  onclose: ((event: { code: number; reason: string }) => void) | null = null;
  onerror: (() => void) | null = null;
  readonly sent: Array<string | Uint8Array> = [];
  readonly closes: Array<{ code: number | undefined; reason: string | undefined }> = [];
  private readonly sentWaiters: Array<(data: string | Uint8Array) => void> = [];

  send(data: string | Uint8Array): void {
    this.sent.push(data);
    for (const waiter of this.sentWaiters.splice(0)) waiter(data);
    if (data === '{"ping":1}') this.onmessage?.({ data: '{"pong":1}' });
  }

  waitForSend(match: (data: string | Uint8Array) => boolean): Promise<string | Uint8Array> {
    const existing = this.sent.find(match);
    if (existing !== undefined) return Promise.resolve(existing);
    return new Promise((resolve) => {
      const check = (data: string | Uint8Array): void => {
        if (match(data)) resolve(data);
        else this.sentWaiters.push(check);
      };
      this.sentWaiters.push(check);
    });
  }

  close(code?: number, reason?: string): void {
    this.closes.push({ code, reason });
  }
}

async function makeDeps(
  ws: RelaySocket,
  now: () => number,
  closed: Array<{ code: number; reason: string }>,
  onDesktopOffline?: () => void
): Promise<{
  deps: RelayConnectorDeps;
  identity: Awaited<ReturnType<typeof generateRelayE2EEServerIdentity>>;
  pairing: ReturnType<typeof relayE2EEPairingMaterial>;
}> {
  const identity = await generateRelayE2EEServerIdentity();
  const pairing = relayE2EEPairingMaterial(identity);
  return {
    identity,
    pairing,
    deps: {
      pairing: () => pairing,
      socketUrl: () => 'wss://relay.invalid/ws/device',
      createSocket: () => ws,
      now,
      ...(onDesktopOffline ? { desktopOffline: onDesktopOffline } : {}),
      closed: (code, reason) => closed.push({ code, reason }),
    },
  };
}

async function advance(
  mockTimers: { tick(ms: number): void },
  stepClock: (ms: number) => void,
  totalMs: number
): Promise<void> {
  let remaining = totalMs;
  while (remaining > 0) {
    const step = Math.min(remaining, 5_000);
    stepClock(step);
    mockTimers.tick(step);
    await Promise.resolve();
    await Promise.resolve();
    remaining -= step;
  }
}

test('unannounced socket keeps the 10 s handshake deadline to detect a dead relay or network', async (t) => {
  t.mock.timers.enable({ apis: ['setTimeout', 'setInterval'] });
  let clock = 1_000;
  const stepClock = (ms: number) => {
    clock += ms;
  };

  const ws = new RelayHoldingSocket();
  const closed: Array<{ code: number; reason: string }> = [];
  const { deps, pairing } = await makeDeps(ws, () => clock, closed);
  const state: ConnectorState = { active: null, current: null, parked: null };
  let rejected: Error | null = null;

  new RelaySession({
    state,
    deps,
    ws,
    pairing,
    reuse: null,
    sink: { frame: () => {}, closed: () => {} },
    resolve: () => assert.fail('must not resolve without a handshake'),
    reject: (error) => {
      rejected = error;
    },
  });

  ws.onopen?.();
  await advance(t.mock.timers, stepClock, 9_999);
  assert.equal(rejected, null);

  await advance(t.mock.timers, stepClock, 1);
  assert.deepEqual(ws.closes, [{ code: 4408, reason: 'relay handshake timed out' }]);
  assert.deepEqual(closed, [{ code: 4408, reason: 'relay handshake timed out' }]);
  assert.match(String(rejected), /4408 relay handshake timed out/);
});

test('fresh socket told desktop-gone marks PC offline and waits past 45 s for 4002 with no racing 4408', async (t) => {
  t.mock.timers.enable({ apis: ['setTimeout', 'setInterval'] });
  let clock = 1_000;
  const stepClock = (ms: number) => {
    clock += ms;
  };

  const ws = new RelayHoldingSocket();
  const closed: Array<{ code: number; reason: string }> = [];
  let offlineCount = 0;
  const { deps, pairing } = await makeDeps(
    ws,
    () => clock,
    closed,
    () => {
      offlineCount += 1;
    }
  );
  const state: ConnectorState = { active: null, current: null, parked: null };
  let rejected: Error | null = null;

  new RelaySession({
    state,
    deps,
    ws,
    pairing,
    reuse: null,
    sink: { frame: () => {}, closed: () => {} },
    resolve: () => assert.fail('must not resolve without a handshake'),
    reject: (error) => {
      rejected = error;
    },
  });

  ws.onopen?.();
  ws.onmessage?.({ data: '{"resync":"desktop-gone"}' });
  await Promise.resolve();
  await Promise.resolve();
  assert.equal(offlineCount, 1, 'PC is shown offline as soon as the relay parks the socket');

  // Survives both the 10 s handshake window and the 45 s relay hold without a client-side 4408 racing 4002.
  await advance(t.mock.timers, stepClock, 50_000);
  assert.equal(rejected, null);
  assert.equal(ws.closes.length, 0);

  // Relay expires the hold with 4002 desktop offline.
  ws.onclose?.({ code: 4002, reason: 'desktop offline' });
  assert.deepEqual(closed, [{ code: 4002, reason: 'desktop offline' }]);
  assert.match(String(rejected), /4002 desktop offline/);
});

test('reused socket parked on desktop-gone waits without racing 4002 and re-arms 10 s deadline once challenged', async (t) => {
  t.mock.timers.enable({ apis: ['setTimeout', 'setInterval'] });
  let clock = 1_000;
  const stepClock = (ms: number) => {
    clock += ms;
  };

  const ws = new RelayHoldingSocket();
  const closed: Array<{ code: number; reason: string }> = [];
  let offlineCount = 0;
  const { deps, pairing } = await makeDeps(
    ws,
    () => clock,
    closed,
    () => {
      offlineCount += 1;
    }
  );
  const state: ConnectorState = { active: null, current: null, parked: null };
  let rejected: Error | null = null;

  new RelaySession({
    state,
    deps,
    ws,
    pairing,
    reuse: { ws, inbox: [], offline: true },
    sink: { frame: () => {}, closed: () => {} },
    resolve: () => assert.fail('must not resolve while desktop stalls after challenge'),
    reject: (error) => {
      rejected = error;
    },
  });

  assert.equal(offlineCount, 1);
  await advance(t.mock.timers, stepClock, 30_000);
  assert.equal(rejected, null, 'parked socket waits for the returning desktop');
  assert.equal(ws.closes.length, 0);

  // Desktop returns and sends a challenge, then stalls before e2ee-ready: the 10 s handshake deadline catches it.
  const challenge = createRelayE2EEChallenge();
  const helloSent = ws.waitForSend((frame) => typeof frame === 'string' && frame.includes('e2ee-hello'));
  ws.onmessage?.({ data: JSON.stringify(challenge) });
  await helloSent;
  await advance(t.mock.timers, stepClock, 9_999);
  assert.equal(rejected, null);

  await advance(t.mock.timers, stepClock, 1);
  assert.deepEqual(ws.closes, [{ code: 4408, reason: 'relay handshake timed out' }]);
  assert.deepEqual(closed, [{ code: 4408, reason: 'relay handshake timed out' }]);
  assert.match(String(rejected), /4408 relay handshake timed out/);
});

test('a ready session parked on desktop-gone marks parked.offline so takeover waits for return and completes', async (t) => {
  t.mock.timers.enable({ apis: ['setTimeout', 'setInterval'] });
  let clock = 1_000;
  const stepClock = (ms: number) => {
    clock += ms;
  };

  const ws = new RelayHoldingSocket();
  const closed: Array<{ code: number; reason: string }> = [];
  let offlineCount = 0;
  const { deps, identity, pairing } = await makeDeps(
    ws,
    () => clock,
    closed,
    () => {
      offlineCount += 1;
    }
  );
  const state: ConnectorState = { active: null, current: null, parked: null };

  const firstReady = new Promise<TransportWriter>((resolve, reject) => {
    new RelaySession({
      state,
      deps,
      ws,
      pairing,
      reuse: null,
      sink: { frame: () => {}, closed: () => {} },
      resolve,
      reject,
    });
  });

  const completeHandshake = async (): Promise<void> => {
    const challenge = createRelayE2EEChallenge();
    const helloSent = ws.waitForSend((frame) => typeof frame === 'string' && frame.includes('e2ee-hello'));
    ws.onmessage?.({ data: JSON.stringify(challenge) });
    const helloRaw = await helloSent;
    assert.equal(typeof helloRaw, 'string');
    const server = await acceptRelayE2EEClientHello(identity, challenge, JSON.parse(helloRaw as string));
    const readyFrame = await server.encryptJson({
      type: 'e2ee-ready',
      version: 1,
      hostName: 'PC',
      ...server.handshakeConfirmation(),
    });
    ws.onmessage?.({ data: readyFrame });
  };

  ws.onopen?.();
  await completeHandshake();
  const firstWriter = await firstReady;

  // Desktop drops: ready session parks with offline=true and reports PC offline immediately.
  ws.onmessage?.({ data: '{"resync":"desktop-gone"}' });
  await firstWriter.settled?.();
  assert.equal(offlineCount, 1);
  assert.equal(state.parked?.offline, true);

  // Connector takes over the parked socket; PC returns 25 s later and reconnects cleanly.
  const parked = state.parked!;
  state.parked = null;
  ws.sent.length = 0;
  const secondReady = new Promise<void>((resolve, reject) => {
    new RelaySession({
      state,
      deps,
      ws: parked.ws,
      pairing,
      reuse: parked,
      sink: { frame: () => {}, closed: () => {} },
      resolve: () => resolve(),
      reject,
    });
  });

  await advance(t.mock.timers, stepClock, 25_000);
  await completeHandshake();
  await secondReady;
  assert.equal(ws.closes.length, 0);
});

test('without webrtc, RelaySession still verifies server transcript when transportWebrtc was offered', async () => {
  const identity = await generateRelayE2EEServerIdentity();
  const pairing = relayE2EEPairingMaterial(identity);
  const ws = new RelayHoldingSocket();
  const state: ConnectorState = { active: null, current: null, parked: null };
  const deps: RelayConnectorDeps = {
    pairing: () => pairing,
    socketUrl: () => 'wss://relay.example/ws',
    createSocket: () => ws,
  };

  const readyPromise = new Promise<TransportWriter>((resolve, reject) => {
    new RelaySession({
      state,
      deps,
      ws,
      pairing,
      reuse: null,
      sink: { frame: () => {}, closed: () => {} },
      resolve,
      reject,
    });
  });

  ws.onopen?.();
  const challenge = { ...createRelayE2EEChallenge(), binaryFrames: 1 as const, transportWebrtc: 1 as const };
  const helloSent = ws.waitForSend((frame) => typeof frame === 'string' && frame.includes('e2ee-hello'));
  ws.onmessage?.({ data: JSON.stringify(challenge) });
  const helloRaw = await helloSent;
  const server = await acceptRelayE2EEClientHello(identity, challenge, JSON.parse(helloRaw as string));
  // Tamper the transcript in e2ee-ready: without the fix, webrtc===undefined skipped confirmHandshake!
  const tamperedReady = await server.encryptBinary({
    type: 'e2ee-ready',
    version: 1,
    hostName: 'PC',
    transcript: 'A'.repeat(43),
  });
  ws.onmessage?.({ data: tamperedReady });
  await assert.rejects(() => readyPromise, /1002 frame failed/);

  // Control: with the matching transcript (still without webrtc), the handshake succeeds.
  const wsOk = new RelayHoldingSocket();
  const stateOk: ConnectorState = { active: null, current: null, parked: null };
  const readyOk = new Promise<TransportWriter>((resolve, reject) => {
    new RelaySession({
      state: stateOk,
      deps: { ...deps, createSocket: () => wsOk },
      ws: wsOk,
      pairing,
      reuse: null,
      sink: { frame: () => {}, closed: () => {} },
      resolve,
      reject,
    });
  });
  wsOk.onopen?.();
  const challengeOk = { ...createRelayE2EEChallenge(), binaryFrames: 1 as const, transportWebrtc: 1 as const };
  const helloOkSent = wsOk.waitForSend((frame) => typeof frame === 'string' && frame.includes('e2ee-hello'));
  wsOk.onmessage?.({ data: JSON.stringify(challengeOk) });
  const serverOk = await acceptRelayE2EEClientHello(identity, challengeOk, JSON.parse((await helloOkSent) as string));
  wsOk.onmessage?.({
    data: await serverOk.encryptBinary({
      type: 'e2ee-ready',
      version: 1,
      hostName: 'PC',
      ...serverOk.handshakeConfirmation(),
    }),
  });
  const writerOk = await readyOk;
  writerOk.close(1000, 'client closed');
});

test('minimumMode transport rejects a legacy-only challenge or missing webrtc fail-closed', async () => {
  const identity = await generateRelayE2EEServerIdentity();
  const pairing = relayE2EEPairingMaterial(identity);
  const ws = new RelayHoldingSocket();
  const state: ConnectorState = { active: null, current: null, parked: null };
  const deps: RelayConnectorDeps = {
    pairing: () => pairing,
    socketUrl: () => 'wss://relay.example/ws',
    createSocket: () => ws,
    minimumMode: () => 'transport',
  };

  const readyPromise = new Promise<TransportWriter>((resolve, reject) => {
    new RelaySession({
      state,
      deps,
      ws,
      pairing,
      reuse: null,
      sink: { frame: () => {}, closed: () => {} },
      resolve,
      reject,
    });
  });

  ws.onopen?.();
  ws.onmessage?.({ data: JSON.stringify({ ...createRelayE2EEChallenge(), binaryFrames: 1 }) });
  await assert.rejects(() => readyPromise, /encryption downgrade/);
  assert.equal(ws.sent.length, 0, 'no e2ee-hello is sent after downgrade rejection');
});

test('legacy RelaySession refuses outbound frames exceeding e2ee-ready uplink ceiling without sending', async () => {
  const identity = await generateRelayE2EEServerIdentity();
  const pairing = relayE2EEPairingMaterial(identity);
  const ws = new RelayHoldingSocket();
  const state: ConnectorState = { active: null, current: null, parked: null };
  const hints: Array<Readonly<Record<string, unknown>>> = [];
  const sinkFrames: string[] = [];
  const deps: RelayConnectorDeps = {
    pairing: () => pairing,
    socketUrl: () => 'wss://relay.example/ws',
    createSocket: () => ws,
    resyncHint: (word) => hints.push(word),
  };

  const readyPromise = new Promise<TransportWriter>((resolve, reject) => {
    new RelaySession({
      state,
      deps,
      ws,
      pairing,
      reuse: null,
      sink: { frame: (text) => sinkFrames.push(text), closed: () => {} },
      resolve,
      reject,
    });
  });

  ws.onopen?.();
  const challenge = createRelayE2EEChallenge();
  const helloSent = ws.waitForSend((frame) => typeof frame === 'string' && frame.includes('e2ee-hello'));
  ws.onmessage?.({ data: JSON.stringify(challenge) });
  const helloRaw = await helloSent;
  const server = await acceptRelayE2EEClientHello(identity, challenge, JSON.parse(helloRaw as string));
  const readyFrame = await server.encryptJson({
    type: 'e2ee-ready',
    version: 1,
    hostName: 'PC',
    uplinkCapacityBytes: 2048,
    uplinkBinaryCeilingBytes: 1024,
    uplinkTextCeilingBytes: 256,
  });
  ws.onmessage?.({ data: readyFrame });
  const writer = await readyPromise;
  ws.sent.length = 0;

  let claimPromise: Promise<void> | undefined;
  writer.send(JSON.stringify({ jsonrpc: '2.0', id: 1, method: 'echo', params: { pad: 'x'.repeat(500) } }), (p) => {
    claimPromise = p;
  });
  await assert.rejects(() => claimPromise!, /payload too large/);
  assert.equal(ws.sent.length, 0, 'oversize legacy frame was never placed on the socket');
  assert.equal(sinkFrames.length, 1, 'local JSON-RPC error frame was emitted to settle pending caller');
  const localError = JSON.parse(sinkFrames[0]!) as {
    id: number;
    error: { code: number; message: string; data: { code: string; detail: { bytes: number; limit: number } } };
  };
  assert.equal(localError.id, 1);
  assert.equal(localError.error.code, -32000);
  assert.equal(localError.error.data.code, RELAY_PAYLOAD_TOO_LARGE_CODE);
  assert.equal(localError.error.data.detail.limit, 256);
  assert.ok(localError.error.data.detail.bytes > 256);
  assert.equal(hints.length, 1);
  const rejection = readRelayPayloadRejection(hints[0], false);
  assert.deepEqual(rejection, {
    bytes: localError.error.data.detail.bytes,
    limit: 256,
    callId: null,
    scope: 'unknown',
  });

  // Next valid frame gets sequence 1 (no sequence gap from the refused frame).
  const okSent = ws.waitForSend((frame) => typeof frame === 'string');
  writer.send(JSON.stringify({ id: 2, method: 'ok' }));
  const boxRaw = (await okSent) as string;
  const box = JSON.parse(boxRaw) as { sequence: number };
  assert.equal(box.sequence, 1, 'refused oversize frame must not advance channel sendSequence');
  assert.deepEqual(await server.decryptJson(box), { id: 2, method: 'ok' });
  writer.close(1000, 'client closed');
});

for (const binaryFrames of [false, true]) {
  test(`ProtocolClient over legacy RelaySession (${binaryFrames ? 'binary' : 'text'}) rejects oversize call immediately and preserves sendSequence`, async () => {
    const identity = await generateRelayE2EEServerIdentity();
    const pairing = relayE2EEPairingMaterial(identity);
    const ws = new RelayHoldingSocket();
    const challenge = binaryFrames ? { ...createRelayE2EEChallenge(), binaryFrames: 1 as const } : createRelayE2EEChallenge();
    const hints: Array<Readonly<Record<string, unknown>>> = [];
    const sequences: number[] = [];
    let server: RelayE2EEChannel | null = null;
    let serverChain: Promise<void> = Promise.resolve();

    const extractSequence = (frame: string | Uint8Array): number => {
      if (typeof frame === 'string') return (JSON.parse(frame) as { sequence: number }).sequence;
      return Number(new DataView(frame.buffer, frame.byteOffset, frame.byteLength).getBigUint64(4, false));
    };
    const sendFromServer = async (payload: unknown): Promise<void> => {
      const sealed = binaryFrames ? await server!.encryptBinary(payload) : await server!.encryptJson(payload);
      ws.onmessage?.({ data: sealed });
    };

    const origSend = ws.send.bind(ws);
    ws.send = (data: string | Uint8Array): void => {
      origSend(data);
      if (data === '{"ping":1}') return;
      serverChain = serverChain.then(async () => {
        if (!server) {
          server = await acceptRelayE2EEClientHello(identity, challenge, JSON.parse(String(data)));
          await sendFromServer({
            type: 'e2ee-ready',
            version: 1,
            hostName: 'PC',
            uplinkCapacityBytes: 4096,
            uplinkBinaryCeilingBytes: 640,
            uplinkTextCeilingBytes: 640,
          });
          return;
        }
        sequences.push(extractSequence(data));
        const msg = (await server.decryptJson(typeof data === 'string' ? JSON.parse(data) : data)) as {
          id?: number;
          method?: string;
        };
        if (msg.method === 'initialize' && msg.id !== undefined) {
          await sendFromServer({ id: msg.id, result: conformanceOptions.initializeResult });
        } else if (msg.method === 'feed/heads' && msg.id !== undefined) {
          await sendFromServer({ id: msg.id, result: { feedIds: [], positions: [] } });
        }
      });
    };

    const connector = createRelayConnector({
      pairing: () => pairing,
      socketUrl: () => 'wss://relay.example/ws',
      createSocket: () => {
        queueMicrotask(() => {
          ws.onopen?.();
          ws.onmessage?.({ data: JSON.stringify(challenge) });
        });
        return ws;
      },
      resyncHint: (word) => hints.push(word),
    });

    const client = await connect({
      target: { id: 'legacy-ceiling-test' },
      connector,
      clientInfo: conformanceOptions.clientInfo,
      capabilities: {},
      clock: { sleep: (ms) => new Promise((resolve) => setTimeout(resolve, ms)) },
      random: () => 0.5,
      requestTimeoutMs: 25_000,
    });

    try {
      // 1. Normal call before oversize refusal.
      assert.equal(await client.confirmFeeds([]), true);
      const countBeforeRefusal = ws.sent.length;
      const lastSeqBeforeRefusal = sequences.at(-1)!;
      assert.ok(lastSeqBeforeRefusal >= 3, `expected at least 3 sent frames before refusal, got ${lastSeqBeforeRefusal}`);

      // 2. Oversize call rejects immediately at ProtocolClient level (never hangs until 25 s timeout).
      const oversizeStart = Date.now();
      await assert.rejects(
        () =>
          client.call('thread/resume', {
            threadId: 't'.repeat(1_200),
            window: { lastItems: 10 },
          }),
        (error: unknown) => {
          const detail = (error as { detail?: { kind?: string; code?: number; data?: { code?: string } } })?.detail;
          assert.equal(detail?.kind, 'rpc');
          assert.equal(detail?.code, -32000);
          assert.equal(detail?.data?.code, RELAY_PAYLOAD_TOO_LARGE_CODE);
          assert.match(String(error), /payload too large/);
          return true;
        }
      );
      assert.ok(Date.now() - oversizeStart < 2_000, 'oversize call must settle immediately without waiting on timeout');
      assert.equal(ws.sent.length, countBeforeRefusal, 'oversize frame never touched the socket');
      assert.equal(hints.length, 1);
      const parsedHint = readRelayPayloadRejection(hints[0], false);
      assert.ok(parsedHint !== null && parsedHint.limit === 640 && (parsedHint.bytes ?? 0) > 640);

      // 3. Subsequent normal call succeeds with strictly consecutive sendSequence (no hole).
      assert.equal(await client.confirmFeeds([]), true);
      assert.equal(
        sequences.at(-1),
        lastSeqBeforeRefusal + 1,
        `expected consecutive sendSequence ${lastSeqBeforeRefusal + 1}, got ${sequences.at(-1)}`
      );

      // 4. Oversize client notification (no id) emits resyncHint without injecting a bogus sink.frame
      // (which would violate ProtocolClient with 1002 response to unknown request) and preserves sendSequence.
      const countBeforeNotify = ws.sent.length;
      const seqBeforeNotify = sequences.at(-1)!;
      client.notify('ui/test', { blob: 'z'.repeat(1_200) });
      // Follow immediately with a normal call; its sequence must stay consecutive and the link must remain open.
      assert.equal(await client.confirmFeeds([]), true);
      assert.equal(ws.sent.length, countBeforeNotify + 1, 'only the subsequent valid call touched the socket');
      assert.equal(sequences.at(-1), seqBeforeNotify + 1, 'refused oversize notification preserved sendSequence');
      assert.equal(hints.length, 2, 'oversize notification surfaced via resyncHint');
    } finally {
      await client.close();
      await serverChain;
    }
  });
}

test('legacy RelaySession delivers local JSON-RPC error before resyncHint even if resyncHint closes the session', async () => {
  const identity = await generateRelayE2EEServerIdentity();
  const pairing = relayE2EEPairingMaterial(identity);
  const ws = new RelayHoldingSocket();
  const state: ConnectorState = { active: null, current: null, parked: null };
  const events: string[] = [];
  let writerRef: TransportWriter | null = null;

  const readyPromise = new Promise<TransportWriter>((resolve, reject) => {
    new RelaySession({
      state,
      deps: {
        pairing: () => pairing,
        socketUrl: () => 'wss://relay.example/ws',
        createSocket: () => ws,
        resyncHint: () => {
          events.push('resyncHint');
          writerRef?.close(1000, 'closed by resyncHint');
        },
      },
      ws,
      pairing,
      reuse: null,
      sink: {
        frame: () => events.push('sink.frame'),
        closed: () => events.push('sink.closed'),
      },
      resolve,
      reject,
    });
  });

  ws.onopen?.();
  const challenge = createRelayE2EEChallenge();
  const helloSent = ws.waitForSend((frame) => typeof frame === 'string' && frame.includes('e2ee-hello'));
  ws.onmessage?.({ data: JSON.stringify(challenge) });
  const helloRaw = await helloSent;
  const server = await acceptRelayE2EEClientHello(identity, challenge, JSON.parse(helloRaw as string));
  ws.onmessage?.({
    data: await server.encryptJson({
      type: 'e2ee-ready',
      version: 1,
      hostName: 'PC',
      uplinkCapacityBytes: 2048,
      uplinkBinaryCeilingBytes: 1024,
      uplinkTextCeilingBytes: 256,
    }),
  });
  writerRef = await readyPromise;

  let claimPromise: Promise<void> | undefined;
  writerRef.send(JSON.stringify({ id: 7, method: 'echo', params: { pad: 'x'.repeat(500) } }), (p) => {
    claimPromise = p;
  });
  await assert.rejects(() => claimPromise!, /payload too large/);
  await new Promise((resolve) => setTimeout(resolve, 0));
  assert.deepEqual(events, ['sink.frame', 'resyncHint', 'sink.closed']);
});

test('legacy RelaySession tracks oversize requests with method-first key order and clears inflight for feed-prefixed responses', async () => {
  const identity = await generateRelayE2EEServerIdentity();
  const pairing = relayE2EEPairingMaterial(identity);
  const ws = new RelayHoldingSocket();
  const state: ConnectorState = { active: null, current: null, parked: null };
  const receivedFrames: string[] = [];

  let session!: RelaySession;
  const readyPromise = new Promise<TransportWriter>((resolve, reject) => {
    session = new RelaySession({
      state,
      deps: {
        pairing: () => pairing,
        socketUrl: () => 'wss://relay.example/ws',
        createSocket: () => ws,
      },
      ws,
      pairing,
      reuse: null,
      sink: {
        frame: (text) => receivedFrames.push(text),
        closed: () => {},
      },
      resolve,
      reject,
    });
  });

  ws.onopen?.();
  const challenge = createRelayE2EEChallenge();
  const helloSent = ws.waitForSend((frame) => typeof frame === 'string' && frame.includes('e2ee-hello'));
  ws.onmessage?.({ data: JSON.stringify(challenge) });
  const helloRaw = await helloSent;
  const server = await acceptRelayE2EEClientHello(identity, challenge, JSON.parse(helloRaw as string));
  ws.onmessage?.({
    data: await server.encryptJson({
      type: 'e2ee-ready',
      version: 1,
      hostName: 'PC',
      uplinkCapacityBytes: 2048,
      uplinkBinaryCeilingBytes: 1024,
      uplinkTextCeilingBytes: 256,
    }),
  });
  const writer = await readyPromise;

  // 1. Oversize request > 4096 bytes with "method" before "id" must still be recognized as a request.
  let claimPromise: Promise<void> | undefined;
  writer.send(
    JSON.stringify({ method: 'echo', id: 42, params: { blob: 'x'.repeat(5_000) } }),
    (p) => {
      claimPromise = p;
    }
  );
  await assert.rejects(() => claimPromise!, /payload too large/);
  await new Promise((resolve) => setTimeout(resolve, 0));
  assert.equal(receivedFrames.length, 1);
  const errFrame = JSON.parse(receivedFrames[0]) as { id?: unknown; error?: { code?: number } };
  assert.equal(errFrame.id, 42);
  assert.equal(errFrame.error?.code, -32000);

  // 2. Normal request followed by a response whose first key is "feed" (not "id") must still clear inflight.
  const sentBefore = ws.sent.length;
  writer.send(JSON.stringify({ id: 99, method: 'ping', params: {} }));
  await ws.waitForSend(() => ws.sent.length > sentBefore);
  ws.onmessage?.({
    data: await server.encryptSerializedJson('{"feed":"thread","id":99,"result":{"ok":true}}'),
  });
  await new Promise((resolve) => setTimeout(resolve, 10));
  // If inflight was cleared, wake() must not treat request 99 as still pending.
  assert.equal((session as unknown as { inflight: Set<unknown> }).inflight.size, 0);
  writer.close(1000, 'done');
});
