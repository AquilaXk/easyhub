import { spawn } from 'node:child_process';
import { randomBytes } from 'node:crypto';
import { watch } from 'node:fs';
import { mkdir, rm, writeFile } from 'node:fs/promises';
import { createServer, request as httpRequest } from 'node:http';
import { basename, dirname, join, resolve } from 'node:path';
import {
  assertSupportedUnitPlatform,
  getProcessCreationTimeMs,
  isSameProcess,
  watchProcessExit,
} from '../dev-isolated-job.mjs';
import { areBuildInputsFresh } from './build-core.mjs';
import {
  DEFAULT_IDLE_MS,
  DEFAULT_START_TIMEOUT_MS,
  DEFAULT_TTL_MS,
  desktopDir,
  isPidAlive,
  LOOPBACK_RELAY,
  lockPath,
  locksDir,
  readJson,
  supervisorScript,
} from './constants.mjs';

/** Spawns the detached instance supervisor and awaits its one-shot loopback ready callback (zero polling). */
export async function launchSupervisor(configPath, { foreground = false, timeoutMs = DEFAULT_START_TIMEOUT_MS } = {}) {
  assertSupportedUnitPlatform();
  const readyToken = randomBytes(16).toString('hex');
  let resolveReady;
  let rejectReady;
  const readyPromise = new Promise((resolveFn, rejectFn) => {
    resolveReady = resolveFn;
    rejectReady = rejectFn;
  });
  const readyServer = createServer(async (req, res) => {
    if (req.headers.authorization !== `Bearer ${readyToken}`) {
      res.writeHead(401, { Connection: 'close' });
      res.end();
      return;
    }
    const chunks = [];
    for await (const chunk of req) chunks.push(chunk);
    const body = JSON.parse(Buffer.concat(chunks).toString('utf8') || '{}');
    res.writeHead(200, { Connection: 'close' });
    res.end('ok');
    if (req.url === '/ready') resolveReady(body);
    else rejectReady(new Error(body.error || 'Supervisor failed to start.'));
  });
  await new Promise((resolveListen, rejectListen) => {
    readyServer.once('error', rejectListen);
    readyServer.listen({ host: '127.0.0.1', port: 0, exclusive: true }, resolveListen);
  });
  const readyPort = readyServer.address().port;
  const supervisor = spawn(
    process.execPath,
    [
      supervisorScript,
      `--config=${configPath}`,
      `--ready-port=${readyPort}`,
      `--ready-token=${readyToken}`,
      ...(foreground ? ['--foreground'] : []),
    ],
    {
      cwd: desktopDir,
      detached: !foreground,
      windowsHide: true,
      stdio: foreground ? ['pipe', 'ignore', 'inherit'] : 'ignore',
    }
  );
  const timer =
    Number.isFinite(timeoutMs) && timeoutMs > 0
      ? setTimeout(() => {
          rejectReady(new Error(`Instance supervisor did not report ready within ${timeoutMs / 1000}s.`));
        }, timeoutMs)
      : null;
  supervisor.once('error', (error) => rejectReady(error));
  supervisor.once('exit', (code, signal) => {
    rejectReady(new Error(`Instance supervisor exited before ready (code=${code}, signal=${signal}).`));
  });
  try {
    const ready = await readyPromise;
    return { supervisor, ready };
  } finally {
    if (timer) clearTimeout(timer);
    readyServer.closeAllConnections?.();
    await new Promise((resolveClose) => readyServer.close(() => resolveClose()));
  }
}

export function formatLeaseInfo(
  lease,
  {
    pageUrl = null,
    copiedAuth = [],
    carriedAuth = [],
    keptAuthHeldBy = null,
    reused = false,
    status = null,
    coreStaleWarning = null,
  } = {}
) {
  const ttlMs = Number.isFinite(lease.ttlMs) ? lease.ttlMs : DEFAULT_TTL_MS;
  const idleMs = Number.isFinite(lease.idleMs) ? lease.idleMs : DEFAULT_IDLE_MS;
  const lastUsedAt = status?.lastUsedAt ?? lease.lastUsedAt ?? lease.startedAt;
  return {
    name: lease.name,
    pid: lease.pid,
    supervisorPid: lease.supervisorPid ?? null,
    cdpPort: lease.cdpPort,
    rendererPort: lease.rendererPort,
    cdpUrl: `http://127.0.0.1:${lease.cdpPort}`,
    rendererUrl: `http://127.0.0.1:${lease.rendererPort}/`,
    ...(pageUrl ? { pageUrl } : {}),
    relayUrl: status?.relayUrl ?? lease.relayUrl ?? 'off',
    mode: lease.mode ?? 'hmr',
    profile: lease.profile,
    dataDir: lease.profile ? join(lease.profile, 'data') : null,
    instanceDir: lease.instanceDir,
    logPath: lease.logPath ?? null,
    lease: lease.leasePath ?? null,
    ownerPid: lease.ownerPid ?? null,
    sessionId: lease.sessionId ?? null,
    startedAt: lease.startedAt,
    lastUsedAt,
    idleMs,
    idleExpiresAt:
      status?.idleExpiresAt !== undefined
        ? status.idleExpiresAt
        : idleMs > 0
          ? new Date(Date.parse(lastUsedAt) + idleMs).toISOString()
          : null,
    expiresAt: new Date(Date.parse(lease.startedAt) + ttlMs).toISOString(),
    reused,
    copiedAuth,
    carriedAuth,
    ...(keptAuthHeldBy ? { keptAuthHeldBy } : {}),
    ...(coreStaleWarning ? { coreStaleWarning } : {}),
  };
}

export function normalizePassEnvSignature(passEnv = [], env = process.env) {
  return [...passEnv]
    .sort()
    .map((key) => `${key}=${env[key] ?? ''}`)
    .join('\0');
}

export function configMatches(lease, want) {
  const cfg = lease.instanceConfig;
  if (!cfg) return false;
  if (cfg.mode !== want.mode) return false;
  if (want.phoneRelay && !LOOPBACK_RELAY.test(lease.relayUrl || '')) return false;
  if (want.relay !== 'off' && lease.relayUrl !== want.relay) return false;
  if (want.relay === 'off' && !want.phoneRelay && cfg.relay !== 'off' && !cfg.phoneRelay) return false;
  if (Boolean(cfg.copyAuth) !== Boolean(want.copyAuth)) return false;
  if (Boolean(cfg.skipOnboarding) !== Boolean(want.skipOnboarding)) return false;
  if ((cfg.configOverlay ?? null) !== (want.configOverlay ? resolve(want.configOverlay) : null)) return false;
  if ((cfg.passEnvSig ?? '') !== want.passEnvSig) return false;
  if ((cfg.inspectMain ?? null) !== (want.inspectMain ?? null)) return false;
  return true;
}

function requiredBuildTargets({ mode, phoneRelay, relayUrl }) {
  const targets = ['main', 'preload', 'native'];
  const hasRelay = phoneRelay || LOOPBACK_RELAY.test(relayUrl || '');
  if (mode === 'capture' || hasRelay) targets.push('renderer');
  if (hasRelay) targets.push('relay');
  return targets;
}

export function sourcesAreFresh(lease, { mode, phoneRelay, currentCoreStamp, checkBuildInputs = areBuildInputsFresh }) {
  const targets = requiredBuildTargets({ mode, phoneRelay, relayUrl: lease.relayUrl });
  const check = checkBuildInputs(lease.buildInputsPath, { targets });
  if (!check?.fresh) return false;
  if (currentCoreStamp) {
    const recCore = lease.coreSourceStamp;
    if (
      !recCore ||
      recCore.path !== currentCoreStamp.path ||
      recCore.size !== currentCoreStamp.size ||
      recCore.mtimeMs !== currentCoreStamp.mtimeMs
    ) {
      return false;
    }
  }
  return true;
}

async function removeLockIfMatches(file, holder) {
  const current = await readJson(file).catch(() => null);
  if (!current) return true;
  if (current.token === holder.token && current.startedAt === holder.startedAt && current.pid === holder.pid) {
    await rm(file, { force: true }).catch(() => {});
    return true;
  }
  return false;
}

function lockStillMatches(current, holder) {
  return Boolean(
    current && current.token === holder.token && current.startedAt === holder.startedAt && current.pid === holder.pid
  );
}

/** Event-driven wait until `file` is released/replaced OR `holder.pid` exits (whichever happens first),
 *  bounded by `remainingMs`. Handles holders like `capture` that release the lock while staying alive. */
function waitForLockReleaseOrHolderExit(
  file,
  holder,
  remainingMs,
  {
    alive = isPidAlive,
    getCreated = getProcessCreationTimeMs,
    watchExit = watchProcessExit,
    platform = process.platform,
  } = {}
) {
  return new Promise((resolveWait, rejectWait) => {
    let settled = false;
    let timer = null;
    let exitPollTimer = null;
    let procWatcher = { cancel() {} };
    let fsWatcher = null;
    let checking = false;

    const finish = (fn, value) => {
      if (settled) return;
      settled = true;
      if (timer) clearTimeout(timer);
      if (exitPollTimer) clearInterval(exitPollTimer);
      procWatcher.cancel();
      try {
        fsWatcher?.close();
      } catch {
        // Ignore close error.
      }
      fn(value);
    };

    const recheckLock = () => {
      if (settled || checking) return;
      checking = true;
      void readJson(file)
        .catch(() => null)
        .then((current) => {
          checking = false;
          if (!lockStillMatches(current, holder)) finish(resolveWait, 'lock-released');
        });
    };

    if (Number.isFinite(remainingMs) && remainingMs > 0) {
      timer = setTimeout(
        () => finish(rejectWait, new Error(`Timed out waiting for lock ${file} held by PID ${holder.pid}.`)),
        remainingMs
      );
    } else if (Number.isFinite(remainingMs) && remainingMs <= 0) {
      finish(rejectWait, new Error(`Timed out waiting for lock ${file} held by PID ${holder.pid}.`));
      return;
    }

    try {
      const lockBase = basename(file);
      fsWatcher = watch(dirname(file), (_event, filename) => {
        if (!filename || String(filename) === lockBase) recheckLock();
      });
      fsWatcher.on('error', () => {});
    } catch {
      // Directory watch unavailable; process-exit watch and timeout remain active.
    }

    if (holder.pid !== process.pid) {
      try {
        procWatcher = watchExit(holder.pid, (why) => finish(resolveWait, `holder-${why}`));
      } catch (error) {
        if (platform === 'win32') {
          if (!fsWatcher) {
            finish(rejectWait, error);
            return;
          }
        } else {
          // No exit event exists for another process's pid off Windows: the holder is looked at on an interval.
          const checkHolder = () => {
            if (!isSameProcess(holder.pid, holder.created, { alive, getCreated })) {
              finish(resolveWait, 'holder-exited');
            }
          };
          checkHolder();
          if (!settled) {
            exitPollTimer = setInterval(checkHolder, 50);
            exitPollTimer.unref?.();
          }
        }
      }
    }

    // Close the window between installing fs.watch and the lock already being removed.
    recheckLock();
  });
}

/** Waits for the lock holder's `/wait` endpoint with no built-in headers/request timeout unless `remainingMs` is finite. */
function waitOnLockEndpoint(port, token, remainingMs) {
  return new Promise((resolveWait) => {
    let settled = false;
    let timer = null;
    const finish = (result) => {
      if (settled) return;
      settled = true;
      if (timer) clearTimeout(timer);
      resolveWait(result);
    };
    const req = httpRequest(
      {
        host: '127.0.0.1',
        port,
        path: '/wait',
        method: 'GET',
        headers: { Authorization: `Bearer ${token}`, Connection: 'close' },
      },
      (res) => {
        res.resume();
        res.once('end', () => {
          const ok = (res.statusCode ?? 0) >= 200 && (res.statusCode ?? 0) < 300;
          finish(ok ? { ok: true, error: null } : { ok: false, error: `HTTP ${res.statusCode}` });
        });
        res.once('close', () => {
          if (!res.complete) finish({ ok: false, error: 'connection closed before response completed' });
        });
        res.once('error', (error) => finish({ ok: false, error: error?.message || String(error) }));
      }
    );
    req.setTimeout(0);
    req.once('error', (error) => finish({ ok: false, error: error?.message || String(error) }));
    if (Number.isFinite(remainingMs)) {
      if (remainingMs <= 0) {
        req.destroy();
        finish({ ok: false, error: 'timed out' });
        return;
      }
      timer = setTimeout(() => {
        req.destroy();
        finish({ ok: false, error: 'timed out' });
      }, remainingMs);
    }
    req.end();
  });
}

/** Coordinates concurrent `ensureInstance` calls for the same session/name with no spin (on Windows no polling either):
 *  records `{ pid, created, port, token }` in an exclusive lockfile; stale locks whose holder exited or whose
 *  PID was reused are reclaimed safely; live holders are awaited via `GET /wait`, lock-release fs event, or
 *  holder process exit. Waits have no artificial deadline unless a caller supplies a finite `timeoutMs`. */
export async function withEnsureLock(
  root,
  name,
  fn,
  {
    timeoutMs = Infinity,
    alive = isPidAlive,
    getCreated = getProcessCreationTimeMs,
    watchExit = watchProcessExit,
    platform = process.platform,
  } = {}
) {
  await mkdir(locksDir(root), { recursive: true });
  const file = lockPath(root, name);
  const selfCreated = getCreated(process.pid);
  const deadline = Number.isFinite(timeoutMs) && timeoutMs > 0 ? Date.now() + timeoutMs : Infinity;

  for (;;) {
    const token = randomBytes(16).toString('hex');
    const waiters = [];
    let settled = null;
    const server = createServer((req, res) => {
      if (req.headers.authorization !== `Bearer ${token}` || req.url !== '/wait') {
        res.writeHead(401, { Connection: 'close' });
        res.end();
        return;
      }
      if (settled) {
        res.writeHead(200, { 'Content-Type': 'application/json', Connection: 'close' });
        res.end(JSON.stringify(settled));
        return;
      }
      waiters.push(res);
      res.once('close', () => {
        const idx = waiters.indexOf(res);
        if (idx !== -1) waiters.splice(idx, 1);
      });
    });
    server.setTimeout(0);
    server.requestTimeout = 0;
    await new Promise((resolveListen, rejectListen) => {
      server.once('error', rejectListen);
      server.listen({ host: '127.0.0.1', port: 0, exclusive: true }, resolveListen);
    });
    const port = server.address().port;
    const lockRecord = {
      pid: process.pid,
      created: selfCreated,
      port,
      token,
      startedAt: new Date().toISOString(),
    };
    let acquired = false;
    try {
      await writeFile(file, JSON.stringify(lockRecord), { flag: 'wx' });
      acquired = true;
    } catch (error) {
      server.closeAllConnections?.();
      await new Promise((resolveClose) => server.close(() => resolveClose()));
      if (error.code !== 'EEXIST') throw error;
    }
    if (acquired) {
      const finish = async (payload) => {
        // Remove the lockfile before waking /wait clients so woken waiters never observe our closing server.
        try {
          await removeLockIfMatches(file, lockRecord);
        } finally {
          settled = payload;
          const closed = new Promise((resolveClose) => server.close(() => resolveClose()));
          const body = JSON.stringify(payload);
          const pending = waiters.splice(0).map(
            (res) =>
              new Promise((resolveEnd) => {
                if (res.destroyed || res.writableEnded) {
                  resolveEnd();
                  return;
                }
                let done = false;
                const finishRes = () => {
                  if (done) return;
                  done = true;
                  resolveEnd();
                };
                res.once('close', finishRes);
                res.once('error', finishRes);
                res.writeHead(200, { 'Content-Type': 'application/json', Connection: 'close' });
                res.end(body, finishRes);
              })
          );
          await Promise.all(pending);
          server.closeIdleConnections?.();
          await closed;
        }
      };
      try {
        const result = await fn();
        await finish({ ok: true });
        return result;
      } catch (error) {
        await finish({ ok: false, error: error.message });
        throw error;
      }
    }

    // Another process holds the lock: verify holder identity (PID + creation time) before waiting.
    const holder = await readJson(file).catch(() => null);
    if (!holder) continue;
    if (!isSameProcess(holder.pid, holder.created, { alive, getCreated })) {
      await removeLockIfMatches(file, holder);
      continue;
    }

    const remainingBeforeWait = Number.isFinite(deadline) ? deadline - Date.now() : Infinity;
    if (remainingBeforeWait <= 0) {
      throw new Error(`Timed out waiting for ensure lock ${file} held by PID ${holder.pid}.`);
    }

    let waitOk = false;
    let waitError = null;
    if (Number.isInteger(holder.port) && holder.port > 0 && holder.token) {
      const result = await waitOnLockEndpoint(holder.port, holder.token, remainingBeforeWait);
      waitOk = result.ok;
      waitError = result.error;
    } else {
      waitError = 'lock record missing wait endpoint';
    }
    if (waitOk) continue;

    // /wait did not complete cleanly: re-check lock and holder identity; never spin on a refused port.
    const after = await readJson(file).catch(() => null);
    if (!lockStillMatches(after, holder)) continue;
    if (!isSameProcess(holder.pid, holder.created, { alive, getCreated })) {
      await removeLockIfMatches(file, holder);
      continue;
    }
    if (holder.pid === process.pid) {
      throw new Error(`Ensure lock ${file} is already held by this process (${process.pid}); cannot wait on self.`);
    }
    const remainingAfterWait = Number.isFinite(deadline) ? deadline - Date.now() : Infinity;
    if (remainingAfterWait <= 0) {
      throw new Error(
        `Ensure lock ${file} is held by live PID ${holder.pid} whose /wait server did not complete (${waitError}).`
      );
    }
    // Wait for either the lock file to be released/changed (holder keeps running) or the holder process to exit.
    let outcome;
    try {
      outcome = await waitForLockReleaseOrHolderExit(file, holder, remainingAfterWait, {
        alive,
        getCreated,
        watchExit,
        platform,
      });
    } catch (error) {
      throw new Error(
        `Ensure lock ${file} is held by live PID ${holder.pid} whose /wait server failed (${waitError}); ${error.message}`
      );
    }
    if (outcome !== 'lock-released') {
      await removeLockIfMatches(file, holder);
    }
  }
}
