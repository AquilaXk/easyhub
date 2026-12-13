import { execFileSync } from 'node:child_process';
import { mkdir, readdir, rm, writeFile } from 'node:fs/promises';
import { homedir } from 'node:os';
import { join, resolve, sep } from 'node:path';
import {
  getProcessCreationTimeMs,
  isSameProcess,
  leaseBelongsToSession,
  resolveCallerSession,
} from '../dev-isolated-job.mjs';
import { assertDebugPortAvailable, devRendererPortFor, persistentDevProfileDir } from '../dev-profile.mjs';
import { carryAuthOut, startedUnkept } from './auth-carry.mjs';
import {
  assertName,
  CDP_PORT_RANGE,
  DEFAULT_TTL_MS,
  desktopDir,
  insideDir,
  instancesDir,
  isPidAlive,
  LOOPBACK_RELAY,
  leasePath,
  leasesDir,
  portsDir,
  RESERVED_PORTS,
  readJson,
  replaceJson,
  sleep,
} from './constants.mjs';

/** Persists the latest activity timestamp to the lease file when it still belongs to the same start. */
export async function updateLeaseLastUsed(root, name, startedAt, lastUsedAt) {
  const path = leasePath(root, name);
  const current = await readJson(path).catch(() => null);
  if (!current || (startedAt && current.startedAt !== startedAt)) return false;
  await replaceJson(path, { ...current, lastUsedAt });
  return true;
}

/** A lease is stale only when its process is gone or its PID was reused by a different process;
 *  live instances are never swept as stale. */
export function leaseIsStale(lease, { alive = isPidAlive, getCreated = getProcessCreationTimeMs } = {}) {
  let runner;
  let expectedCreated;
  if (lease.supervisorPid !== undefined && lease.supervisorPid !== null) {
    runner = lease.supervisorPid;
    expectedCreated = lease.supervisorCreated;
  } else if (lease.pid !== undefined && lease.pid !== null) {
    runner = lease.pid;
    expectedCreated = lease.appCreated;
  } else {
    runner = lease.starterPid;
    expectedCreated = lease.starterCreated;
  }
  return !isSameProcess(runner, expectedCreated, { alive, getCreated });
}

/** Claim the name atomically (exclusive create); a stale holder is reclaimed once. */
export async function acquireLease(
  root,
  name,
  {
    ttlMs = DEFAULT_TTL_MS,
    now = Date.now(),
    alive = isPidAlive,
    getCreated = getProcessCreationTimeMs,
    list,
    devProfileDir,
  } = {}
) {
  assertName(name);
  await mkdir(leasesDir(root), { recursive: true });
  const lease = {
    name,
    starterPid: process.pid,
    starterCreated: getCreated(process.pid),
    startedAt: new Date(now).toISOString(),
    ttlMs,
  };
  for (let attempt = 0; attempt < 2; attempt += 1) {
    try {
      await writeFile(leasePath(root, name), JSON.stringify(lease, null, 2), { flag: 'wx' });
      return lease;
    } catch (error) {
      if (error.code !== 'EEXIST') throw error;
      const holder = await readJson(leasePath(root, name));
      if (holder && !leaseIsStale(holder, { alive, getCreated })) {
        throw new Error(
          `Isolated instance "${name}" is running (pid ${holder.pid ?? holder.starterPid}). ` +
            'Stop it with dev:isolated:stop -- --name ' +
            name +
            ', or pick another --name.'
        );
      }
      if (holder) {
        const stopped = await stopInstance(root, holder, { ...(list ? { list } : {}), devProfileDir });
        if (stopped.unsaved) throw new Error(`Isolated instance "${name}" was not stopped: ${stopped.unsaved}`);
      } else await rm(leasePath(root, name), { force: true });
    }
  }
  throw new Error(`Could not claim isolated instance name "${name}".`);
}

/** Reserve a CDP port (exclusive file create) whose CDP and renderer ports are both free. */
export async function allocatePorts(
  root,
  name,
  { range = CDP_PORT_RANGE, probe = portIsFree, start = Math.floor(Math.random() * (range[1] - range[0] + 1)) } = {}
) {
  await mkdir(portsDir(root), { recursive: true });
  const span = range[1] - range[0] + 1;
  for (let index = 0; index < span; index += 1) {
    const cdpPort = range[0] + ((start + index) % span);
    const rendererPort = devRendererPortFor(cdpPort);
    if (RESERVED_PORTS.has(cdpPort) || RESERVED_PORTS.has(rendererPort)) continue;
    const reservation = join(portsDir(root), `${cdpPort}.json`);
    try {
      await writeFile(reservation, JSON.stringify({ name, pid: process.pid, rendererPort }), { flag: 'wx' });
    } catch (error) {
      if (error.code === 'EEXIST') continue;
      throw error;
    }
    if ((await probe(cdpPort)) && (await probe(rendererPort))) return { cdpPort, rendererPort };
    await rm(reservation, { force: true });
  }
  throw new Error(`No free CDP/renderer port pair in ${range[0]}-${range[1]}.`);
}

export async function portIsFree(port) {
  try {
    await assertDebugPortAvailable(port);
    return true;
  } catch {
    return false;
  }
}

/** The variables that make the core read a provider's own credential from another file than its data folder's
 *  (native/core/crates/easyhub-ai/src/accounts/mod.rs OWN_FILES). */
const CREDENTIAL_PATH_VARIABLES = [
  'OPENAI_OAUTH_CREDENTIALS_PATH',
  'ANTHROPIC_OAUTH_CREDENTIALS_PATH',
  'GROK_OAUTH_CREDENTIALS_PATH',
  'MUSE_CODE_OAUTH_CREDENTIALS_PATH',
  'COMMAND_CODE_OAUTH_CREDENTIALS_PATH',
  'OPENCODE_GO_OAUTH_CREDENTIALS_PATH',
  'MIMO_OAUTH_CREDENTIALS_PATH',
  'CURSOR_OAUTH_CREDENTIALS_PATH',
  'DEVIN_OAUTH_CREDENTIALS_PATH',
];

/** Throws unless every data location sits inside the instance and no port is a shared one. */
export function assertIsolation(env, { instanceDir, cdpPort, rendererPort, parent = process.env }) {
  if (RESERVED_PORTS.has(cdpPort) || RESERVED_PORTS.has(rendererPort)) {
    throw new Error(`Port ${cdpPort}/${rendererPort} belongs to the shared 9342 dev app.`);
  }
  const forbidden = [
    join(homedir(), '.easyhub'),
    parent.APPDATA && join(parent.APPDATA, 'easyhub-desktop'),
    parent.APPDATA && join(parent.APPDATA, 'EasyHub'),
    persistentDevProfileDir('default', parent),
    desktopDir,
  ].filter(Boolean);
  const keys = [
    'EASYHUB_DESKTOP_USER_DATA',
    'EASYHUB_HOME',
    'EASYHUB_CONFIG_DIR',
    'EASYHUB_DATA_DIR',
    'EASYHUB_RUNTIME_ROOT',
    'EASYHUB_BRIDGE_DISCOVERY_DIR',
    'EASYHUB_PROJECTS_FILE',
    'EASYHUB_USER_DATA_BACKUP_ROOT',
    'EASYHUB_DEV_VITE_CACHE_DIR',
  ];
  for (const key of keys) {
    const value = env[key];
    if (!value || !insideDir(value, instanceDir)) throw new Error(`${key} is not inside the instance (${value}).`);
    const shared = forbidden.find((path) => insideDir(value, path) || insideDir(path, value));
    if (shared) throw new Error(`${key} overlaps a shared location: ${shared}`);
  }
  for (const key of CREDENTIAL_PATH_VARIABLES) {
    const value = env[key];
    if (!value) continue;
    const shared = forbidden.find((path) => insideDir(value, path) || insideDir(path, value));
    if (shared) throw new Error(`${key} names a credential file in a shared location: ${shared}`);
  }
  if (env.EASYHUB_RELAY_URL !== 'off' && !LOOPBACK_RELAY.test(env.EASYHUB_RELAY_URL || '')) {
    throw new Error('An isolated instance must not dial the relay (only a loopback --relay).');
  }
}

export function listProcesses({ withMemory = false } = {}) {
  if (process.platform === 'win32') {
    const props = withMemory
      ? 'ProcessId,ParentProcessId,CommandLine,WorkingSetSize,@{n="Created";e={if ($_.CreationDate) { [DateTimeOffset]::new($_.CreationDate).ToUnixTimeMilliseconds() }}}'
      : 'ProcessId,ParentProcessId,CommandLine,@{n="Created";e={if ($_.CreationDate) { [DateTimeOffset]::new($_.CreationDate).ToUnixTimeMilliseconds() }}}';
    const raw = execFileSync(
      'powershell.exe',
      [
        '-NoLogo',
        '-NoProfile',
        '-Command',
        `Get-CimInstance Win32_Process | Select-Object ${props} | ConvertTo-Json -Compress`,
      ],
      { encoding: 'utf8', maxBuffer: 64 * 1024 * 1024, windowsHide: true }
    );
    // Windows never rewrites a dead parent's pid in ParentProcessId, so `created` lets a
    // reused parent pid be told apart from the real parent (see instanceProcessIds).
    return [JSON.parse(raw || '[]')].flat().map((row) => ({
      pid: row.ProcessId,
      ppid: row.ParentProcessId,
      cmd: row.CommandLine ?? '',
      created: Number.isFinite(row.Created) ? row.Created : undefined,
      ...(withMemory ? { rssBytes: Number.isFinite(row.WorkingSetSize) ? row.WorkingSetSize : 0 } : {}),
    }));
  }
  const cols = withMemory ? 'pid=,ppid=,rss=,args=' : 'pid=,ppid=,args=';
  const raw = execFileSync('ps', ['-A', '-o', cols], { encoding: 'utf8', maxBuffer: 64 * 1024 * 1024 });
  return raw.split('\n').flatMap((line) => {
    if (withMemory) {
      const match = /^\s*(\d+)\s+(\d+)\s+(\d+)\s(.*)$/.exec(line);
      return match
        ? [{ pid: Number(match[1]), ppid: Number(match[2]), rssBytes: Number(match[3]) * 1024, cmd: match[4] }]
        : [];
    }
    const match = /^\s*(\d+)\s+(\d+)\s(.*)$/.exec(line);
    return match ? [{ pid: Number(match[1]), ppid: Number(match[2]), cmd: match[3] }] : [];
  });
}

/** Every process naming the instance directory on its command line and all their descendants started after the lease.
 *  Nothing matched by bare PID or image name is ever included. `ancestors` (killed: pid → creation time) only adopt
 *  orphans. Windows keeps a dead parent's pid in ParentProcessId, so a child counts only when it started after its
 *  parent (and at or after `minCreatedAt`). */
export function instanceProcessIds(
  processes,
  { ancestors = new Map(), needle, minCreatedAt, self = process.pid } = {}
) {
  // Normalize slashes on Windows so postgres (`-D "C:/.../instances/..."`) matches backslash instanceDir paths.
  const fold = (text) =>
    process.platform === 'win32' ? String(text).replaceAll('\\', '/').toLowerCase() : String(text);
  const marker = needle ? fold(needle) : null;
  const afterLease = (row) =>
    !Number.isFinite(minCreatedAt) || typeof row.created !== 'number' || row.created >= minCreatedAt;
  const ids = new Set();
  for (const row of processes) {
    if (row.pid !== self && marker && fold(row.cmd).includes(marker) && afterLease(row)) {
      ids.add(row.pid);
    }
  }
  const createdOf = new Map(processes.map((row) => [row.pid, row.created]));
  // Never seed `parents` with `self`, otherwise a supervisor cleaning itself up adopts its own `listProcesses` shell.
  const parents = new Map([...ancestors, ...[...ids].map((pid) => [pid, createdOf.get(pid)])]);
  parents.delete(self);
  // A killed ancestor's pid that is live again with another creation time now belongs
  // to an unrelated process; only children started before that reuse are orphans of ours.
  const reusedAt = (pid) => {
    if (!ancestors.has(pid)) return undefined;
    const recorded = ancestors.get(pid);
    const live = createdOf.get(pid);
    return recorded !== undefined && live !== undefined && live !== recorded ? live : undefined;
  };
  const startedAfter = (row) => {
    if (!afterLease(row)) return false;
    const parentCreated = parents.get(row.ppid);
    if (parentCreated === undefined || row.created === undefined) return true;
    const reuse = reusedAt(row.ppid);
    return row.created >= parentCreated && (reuse === undefined || row.created < reuse);
  };
  for (let size = -1; size !== parents.size; ) {
    size = parents.size;
    for (const row of processes) {
      if (parents.has(row.ppid) && !parents.has(row.pid) && startedAfter(row)) {
        parents.set(row.pid, row.created);
        ids.add(row.pid);
      }
    }
  }
  ids.delete(self);
  const live = new Set(processes.map((row) => row.pid));
  return [...ids].filter((pid) => live.has(pid));
}

/** Call the running supervisor's loopback control endpoint, or null when absent/unreachable.
 *  Loopback TCP fails immediately with ECONNREFUSED/ECONNRESET if the supervisor is not running. */
export async function querySupervisor(lease, path, { method = 'GET', body, signal } = {}) {
  if (!Number.isInteger(lease?.controlPort) || !lease?.controlToken) return null;
  try {
    const response = await fetch(`http://127.0.0.1:${lease.controlPort}${path}`, {
      method,
      headers: {
        Authorization: `Bearer ${lease.controlToken}`,
        ...(body !== undefined ? { 'Content-Type': 'application/json' } : {}),
      },
      ...(body !== undefined ? { body: JSON.stringify(body) } : {}),
      ...(signal ? { signal } : {}),
    });
    if (!response.ok) return null;
    return await response.json();
  } catch {
    return null;
  }
}

/** Find a live lease matching a CDP port under `root`. */
export async function findLeaseByPort(root, cdpPort) {
  const port = Number(cdpPort);
  if (!Number.isInteger(port)) return null;
  const leases = await readLeases(root);
  return leases.find((lease) => lease.cdpPort === port && !leaseIsStale(lease)) ?? null;
}

/** Reset and persist the idle timestamp of an isolated instance (identified by CDP port or name). */
export async function touchInstance(root, portOrName) {
  const leases = await readLeases(root);
  const asPort = Number(portOrName);
  const lease = leases.find(
    (entry) =>
      !leaseIsStale(entry) && (entry.name === portOrName || (Number.isInteger(asPort) && entry.cdpPort === asPort))
  );
  if (!lease) return null;
  const status = await querySupervisor(lease, '/touch', { method: 'POST' });
  return { lease, status };
}

/** The DevTools endpoint of the instance's phone browser, which its supervisor starts with `command` on the first call
 *  and keeps until the instance ends. */
export async function phoneBrowserEndpoint(lease, command) {
  const res = await querySupervisor(lease, '/browser/phone', { method: 'POST', body: { command } });
  if (!res?.endpoint) {
    throw new Error(`The supervisor of ${lease.name} started no phone browser with ${command.join(' ')}.`);
  }
  return res.endpoint;
}

/** Kill every process whose command line carries the instance directory (created at/after the lease) and its descendants. */
export async function killInstanceProcesses(lease, { list = listProcesses } = {}) {
  const minCreatedAt = lease.startedAt ? Date.parse(lease.startedAt) : undefined;
  const killed = new Map(); // pid → creation time
  let remaining = [];
  for (let round = 0; round < 20; round += 1) {
    const processes = list();
    remaining = instanceProcessIds(processes, {
      ancestors: killed,
      needle: lease.instanceDir && join(lease.instanceDir, sep),
      minCreatedAt: Number.isFinite(minCreatedAt) ? minCreatedAt : undefined,
    });
    if (remaining.length === 0) break;
    const createdOf = new Map(processes.map((row) => [row.pid, row.created]));
    for (const pid of remaining) {
      try {
        process.kill(pid, 'SIGKILL');
        killed.set(pid, createdOf.get(pid));
      } catch {
        // Already gone.
      }
    }
    await sleep(500);
  }
  return { killed: [...killed.keys()], remaining };
}

/** Stop an instance: supervisor /stop (atomic Job Object kill) or instanceDir+created fallback, then auth save and cleanup. */
export async function stopInstance(
  root,
  lease,
  { devProfileDir = persistentDevProfileDir('default'), skipControlStop = false, preKilled = [], ...options } = {}
) {
  if (
    !skipControlStop &&
    Number.isInteger(lease?.controlPort) &&
    lease?.controlToken &&
    Number.isInteger(lease?.supervisorPid) &&
    lease.supervisorPid !== process.pid &&
    isSameProcess(lease.supervisorPid, lease.supervisorCreated, { alive: isPidAlive })
  ) {
    const controlled = await querySupervisor(lease, '/stop', { method: 'POST' });
    if (controlled && typeof controlled.removed === 'boolean') return controlled;
  }
  const { killed: newlyKilled, remaining } = await killInstanceProcesses(lease, options);
  const killed = [...new Set([...preKilled, ...newlyKilled])];
  let removed = true;
  if (
    lease.instanceDir &&
    (!insideDir(lease.instanceDir, instancesDir(root)) || resolve(lease.instanceDir) === resolve(instancesDir(root)))
  ) {
    throw new Error(`Refusing to delete ${lease.instanceDir}: not an isolated instance directory.`);
  }
  let carried = [];
  if (lease.instanceDir && (lease.authCarry?.seeded || startedUnkept(lease))) {
    // Saved only once no process of the instance can still rotate a token; an instance not saved is never deleted.
    let unsaved = remaining.length ? `processes ${remaining.join(', ')} still run` : null;
    if (!unsaved) {
      try {
        carried = await carryAuthOut(root, lease, devProfileDir);
      } catch (error) {
        unsaved = error.message;
      }
    }
    if (unsaved) {
      return {
        name: lease.name,
        killed,
        remaining,
        removed: false,
        carried,
        unsaved: `its provider sign-ins were not saved, so ${lease.instanceDir} and its lease stay (${unsaved}).`,
      };
    }
  }
  if (lease.instanceDir) {
    removed = false;
    for (let attempt = 0; attempt < 20 && !removed; attempt += 1) {
      try {
        // fs.rm removes junctions/symlinks themselves, never their targets.
        await rm(lease.instanceDir, { recursive: true, force: true, maxRetries: 3 });
        removed = true;
      } catch {
        await sleep(500);
      }
    }
  }
  if (Number.isInteger(lease.cdpPort)) {
    const reservation = join(portsDir(root), `${lease.cdpPort}.json`);
    if ((await readJson(reservation).catch(() => null))?.name === lease.name) await rm(reservation, { force: true });
  }
  // A directory Windows still locks keeps its lease, so the next sweep retries.
  if (removed && remaining.length === 0) {
    const current = await readJson(leasePath(root, lease.name)).catch(() => null);
    if (!current || current.startedAt === lease.startedAt) await rm(leasePath(root, lease.name), { force: true });
  }
  return { name: lease.name, killed, remaining, removed, carried };
}

/** Called by the supervisor itself after terminating its Job Object to save auth and delete instance files. */
export async function cleanupStoppedInstance(root, name, { devProfileDir, killed = [] } = {}) {
  const lease = await readJson(leasePath(root, name)).catch(() => null);
  if (!lease) return { name, killed, remaining: [], removed: true, carried: [] };
  return stopInstance(root, lease, { devProfileDir, skipControlStop: true, preKilled: killed });
}

export async function readLeases(root) {
  const names = await readdir(leasesDir(root)).catch(() => []);
  const leases = [];
  for (const file of names.filter((entry) => entry.endsWith('.json'))) {
    const lease = await readJson(join(leasesDir(root), file)).catch(() => null);
    if (lease?.name) leases.push(lease);
  }
  return leases;
}

/** Reclaim dead leases, then reservations and directories no lease owns.
 *  With `all: true`, stops live leases of the calling session (or every session when `allSessions: true`). */
export async function sweep(
  root,
  {
    all = false,
    allSessions = false,
    caller = null,
    alive = isPidAlive,
    getCreated = getProcessCreationTimeMs,
    list = listProcesses,
    devProfileDir,
  } = {}
) {
  const session =
    all && !allSessions
      ? (caller ?? resolveCallerSession(process.env, { processes: list(), selfPid: process.pid }))
      : null;
  const results = [];
  for (const lease of await readLeases(root)) {
    const stale = leaseIsStale(lease, { alive, getCreated });
    const owned = all && (allSessions || leaseBelongsToSession(lease, session));
    if (stale || owned) {
      results.push(await stopInstance(root, lease, { list, devProfileDir }));
    }
  }
  // List reservations and directories BEFORE reading leases: a starter writes
  // its lease before either, so anything listed here already has its lease.
  const portFiles = await readdir(portsDir(root)).catch(() => []);
  const instanceEntries = await readdir(instancesDir(root)).catch(() => []);
  const live = await readLeases(root);
  const owners = new Set(live.map((lease) => lease.name));
  for (const file of portFiles) {
    const reservation = await readJson(join(portsDir(root), file)).catch(() => null);
    if (!reservation || !owners.has(reservation.name)) await rm(join(portsDir(root), file), { force: true });
  }
  const used = new Set(live.map((lease) => lease.instanceDir && resolve(lease.instanceDir)));
  for (const entry of instanceEntries) {
    const instanceDir = join(instancesDir(root), entry);
    // A starter creates its lease before its directory, so an unowned one is debris.
    if (!used.has(resolve(instanceDir))) {
      results.push(await stopInstance(root, { name: `orphan:${entry}`, instanceDir }, { list }));
    }
  }
  return results;
}
