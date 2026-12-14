import { startSocketDiagnostics } from '../relay-diagnostics.mjs';
import { failHookPending } from '../relay-hook.mjs';
import { INGRESS_STALL_TIMEOUT_MS, INGRESS_WAIT_TIMEOUT_MS, releaseIngressLeg } from '../relay-transport.mjs';

const SWEEP_DRAIN_GRACE_WINDOWS = 2;

export function sweepLegs(wss) {
  for (const ws of wss.clients) {
    const ingress = ws.ingress;
    // A leg holding a slice of the receive budget without making progress is
    // box memory pinned by a peer that went quiet mid-frame.
    if (ingress?.holding && Date.now() - ingress.progressAt > INGRESS_STALL_TIMEOUT_MS) {
      releaseIngressLeg(ws);
      try {
        ws.close(4008, 'slow producer');
      } catch {
        /* already gone */
      }
      continue;
    }
    // A leg parked for ingress admission is not being READ, so it cannot
    // answer a ping: sweeping it would turn backpressure into a disconnect.
    // Its wait is what is bounded instead.
    if (ingress?.waiting) {
      if (Date.now() - ingress.waitingSince > INGRESS_WAIT_TIMEOUT_MS) {
        releaseIngressLeg(ws);
        try {
          ws.close(4009, 'relay busy');
        } catch {
          /* already gone */
        }
      }
      continue;
    }
    if (ws.isAlive === false) {
      const draining = ws.legPausedUplink || ws.legPausedIngress || (ws.bufferedAmount || 0) > 0;
      if (draining) {
        ws.sweepGrace = (ws.sweepGrace || 0) + 1;
        if (ws.sweepGrace <= SWEEP_DRAIN_GRACE_WINDOWS) continue;
      }
      // A terminate reaches the peer as a bare 1006 that names nobody, so the
      // sweep says here that IT was the one that cut a silent leg.
      console.log(`[relay] sweep terminated leg ${ws.sweepTarget || 'role=unknown'}`);
      try {
        ws.terminate();
      } catch {
        /* already gone */
      }
      continue;
    }
    ws.isAlive = false;
    ws.sweepGrace = 0;
    try {
      ws.ping();
    } catch {
      /* surfaced as close */
    }
  }
}

async function closeRelay({ heartbeat, socketDiagnostics, wss, server, store, liveDesktops, liveHooks, feedback }) {
  clearInterval(heartbeat);
  socketDiagnostics.stop();
  // Stop timers and let any in-flight send settle before the process exits.
  await feedback.close();
  for (const entry of liveDesktops.values()) {
    if (entry.offlineTimer) clearTimeout(entry.offlineTimer);
    try {
      entry.socket?.terminate();
    } catch {
      /* already gone */
    }
    for (const phone of entry.clients.values()) {
      try {
        phone.terminate();
      } catch {
        /* already gone */
      }
    }
  }
  liveDesktops.clear();
  for (const entry of liveHooks.values()) {
    failHookPending(entry);
    try {
      entry.socket.terminate();
    } catch {
      /* already gone */
    }
  }
  liveHooks.clear();
  // Flush any debounced device registration before the process goes away.
  store.saveOrLog();
  await new Promise((resolveClose) => wss.close(() => resolveClose()));
  await new Promise((resolveClose) => server.close(() => resolveClose()));
}

export async function finishRelayStart({ server, wss, store, liveDesktops, liveHooks, feedback, port }) {
  try {
    await new Promise((resolveListen, rejectListen) => {
      server.once('error', rejectListen);
      server.listen(port, '0.0.0.0', () => {
        server.removeListener('error', rejectListen);
        resolveListen();
      });
    });
  } catch (error) {
    await feedback.close();
    throw error;
  }
  const heartbeat = setInterval(() => sweepLegs(wss), 10_000);
  heartbeat.unref?.();
  const socketDiagnostics = startSocketDiagnostics({ liveDesktops });
  const address = server.address();
  const boundPort = typeof address === 'object' && address ? address.port : port;
  let closed = false;
  const close = async () => {
    if (closed) return;
    closed = true;
    await closeRelay({ heartbeat, socketDiagnostics, wss, server, store, liveDesktops, liveHooks, feedback });
  };
  return { port: boundPort, store, close };
}
