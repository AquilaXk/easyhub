//   npm run dev:isolated -- --name <tag> [--copy-auth] [--onboarding] [--ttl-minutes=120] [--idle-minutes=7]
//     [--hmr] [--phone-relay] [--reuse] [--require-fresh-core] [--owner-pid=<pid>] [--foreground]
//   npm run dev:isolated:ensure -- [--name <tag>] [--phone-relay] [--hmr] [--copy-auth] [--require-fresh-core]
//   npm run dev:isolated:capture -- --out <file-or-dir> [--phone] [--eval <file> ...] [--require-fresh-core]
//
// Build modes:
//   default (capture): runs an unminified static `electron-vite build --mode development` served from disk.
//     Note: this static build runs production React and bundled CSS, so it is close to the shipped app but
//     is NOT the live Vite HMR dev build. Use `--hmr` when actively iterating on live renderer edits.
// Session ownership & observed use:
//   Each session owns its own instance; `ensure` and `capture` reuse only the calling session's instance
//   (never another agent's) and automatically rebuild if any file read by the build changed.
//   Clients reach CDP through the supervisor, so any attached CDP client pauses idle shutdown and its
//   disconnect starts the backstop idle period (10 min, matching runtime IDLE_RELEASE_MS in
//   native/core/crates/easyhub-agent/src/agent_tool/idle_release.rs).
//
// Every start hands the instance the provider sign-ins kept in the kept dev profile's dev-isolated-auth folder,
// refresh tokens included, and its stop (or the start or sweep that reclaims it) saves the instance's provider
// sign-ins, those it was handed and those made in it, back there. One live instance at a time holds them: another
// start while it runs gets none and saves none. The kept dev app never reads that folder.
// --copy-auth also copies the kept dev profile's own sign-ins and model routes without their refresh tokens: refresh
// tokens rotate, so an instance that refreshed one would sign the kept profile out.
//   --config-overlay=<json file>  deep-merged into the seeded config before the core starts
//   --pass-env=NAME,NAME          EASYHUB_* names of this shell kept in the instance env (never a name the
//                                 isolation sets itself); EASYHUBD_TEST_HOOKS and EASYHUB_DEV_COMPUTER_RUN reach
//                                 only a dev core: a packaged app strips them (src/main/protocol/local-core.ts)
//   --inspect-main=<port>         V8 inspector of the Electron main process
//   --hmr                         run electron-vite dev for live renderer HMR (default: static dev build with production React & bundled CSS)
//   --phone-relay                 run a loopback phone relay inside the instance supervisor
//   --reuse                       reuse this session's compatible fresh live instance instead of starting another
//   --require-fresh-core          refuse to start if the dev core binary is older than its Rust sources (default: warn)
//   --idle-minutes=<N>            shut down after N idle minutes with no attached client (default: 7, matching runtime IDLE_RELEASE_MS; 0 disables)
//   --owner-pid=<pid>             shut down automatically when <pid> exits (default: persistent ancestor)
//   --foreground                  stay attached to stdin/signals and shut down when closed
//   npm run dev:isolated:stop -- --name <tag> | --all [--all-sessions]
//   npm run dev:isolated:sweep [-- --all] [--all-sessions]
//   npm run dev:isolated:list
import { spawn } from 'node:child_process';
import { randomBytes } from 'node:crypto';
import { existsSync, statSync } from 'node:fs';
import { mkdir, writeFile } from 'node:fs/promises';
import { join, resolve, sep } from 'node:path';
import { pathToFileURL } from 'node:url';
import { parseArgs } from 'node:util';
import { refreshStaleLocalBinaries } from '../../../scripts/native-release-status.mjs';
import { restoreProviderConfig, seedInstanceAuth } from './dev-isolated/auth-carry.mjs';
import {
  applyConfigOverlay,
  applyPassEnv,
  areBuildInputsFresh,
  assertCoreBinary,
  buildIsolatedDevBundle,
  instanceEnv,
  parsePassEnv,
  prepareAppDir,
  recordNativeBuildInputs,
  resolveDevCore,
  seedReadyConfig,
  stageInstanceCore,
  waitForRenderer,
} from './dev-isolated/build-core.mjs';
import {
  assertName,
  DEFAULT_IDLE_MS,
  DEFAULT_START_TIMEOUT_MS,
  DEFAULT_TTL_MS,
  desktopDir,
  HELP_TEXT,
  instancesDir,
  isolatedRoot,
  LOOPBACK_RELAY,
  leasePath,
  readJson,
  replaceJson,
} from './dev-isolated/constants.mjs';
import {
  configMatches,
  formatLeaseInfo,
  launchSupervisor,
  normalizePassEnvSignature,
  sourcesAreFresh,
  withEnsureLock,
} from './dev-isolated/ensure-lock.mjs';
import {
  acquireLease,
  allocatePorts,
  instanceProcessIds,
  leaseIsStale,
  listProcesses,
  querySupervisor,
  readLeases,
  stopInstance,
  sweep,
} from './dev-isolated/processes.mjs';
import {
  assertSupportedUnitPlatform,
  getProcessCreationTimeMs,
  leaseBelongsToSession,
  resolveCallerSession,
} from './dev-isolated-job.mjs';
import { buildMainNativeModule, buildWindowLibrary, persistentDevProfileDir } from './dev-profile.mjs';
import { electronBinary } from './electron-binary.mjs';

export { carryStoreDir, copyDevAuth, restoreProviderConfig, seedInstanceAuth } from './dev-isolated/auth-carry.mjs';
export {
  applyConfigOverlay,
  applyPassEnv,
  areBuildInputsFresh,
  assertCoreBinary,
  assertFreshCoreBinary,
  findCargoGateScript,
  inspectCoreBinaryFreshness,
  instanceEnv,
  mergeConfigOverlay,
  parsePassEnv,
  prepareAppDir,
  queryCargoGateTarget,
  recordNativeBuildInputs,
  resolveDevCore,
  resolveDevCoreBinary,
  seedReadyConfig,
  stageInstanceCore,
} from './dev-isolated/build-core.mjs';
export {
  CDP_PORT_RANGE,
  DEFAULT_CAPTURE_NAME,
  DEFAULT_IDLE_MS,
  DEFAULT_START_TIMEOUT_MS,
  DEFAULT_TTL_MS,
  isolatedRoot,
  isPidAlive,
  RUNTIME_IDLE_RELEASE_SOURCE,
  readRuntimeIdleReleaseMs,
} from './dev-isolated/constants.mjs';
export { withEnsureLock } from './dev-isolated/ensure-lock.mjs';
export {
  acquireLease,
  allocatePorts,
  assertIsolation,
  cleanupStoppedInstance,
  findLeaseByPort,
  instanceProcessIds,
  killInstanceProcesses,
  leaseIsStale,
  listProcesses,
  phoneBrowserEndpoint,
  portIsFree,
  querySupervisor,
  readLeases,
  stopInstance,
  sweep,
  touchInstance,
  updateLeaseLastUsed,
} from './dev-isolated/processes.mjs';

/** Reuses the calling session's compatible, source-fresh live instance (never another session's)
 *  or builds and starts one. Concurrent calls from the same session wait on the first and reuse it. */
export async function ensureInstance({
  name,
  ttlMs = DEFAULT_TTL_MS,
  idleMs = DEFAULT_IDLE_MS,
  copyAuth = false,
  skipOnboarding = true,
  timeoutMs = DEFAULT_START_TIMEOUT_MS,
  root = isolatedRoot(),
  relay = 'off',
  phoneRelay = false,
  hmr = false,
  requireFreshCore = false,
  devProfileDir = persistentDevProfileDir('default'),
  configOverlay = null,
  passEnv = [],
  inspectMain = null,
  ownerPid,
  foreground = false,
  caller,
  checkBuildInputs = areBuildInputsFresh,
  coreSourceStamp,
  startFn = startInstance,
} = {}) {
  const session =
    caller ?? resolveCallerSession(process.env, { processes: listProcesses(), selfPid: process.pid, ownerPid });
  const targetName = name || session.defaultName;
  assertName(targetName);
  const mode = hmr ? 'hmr' : 'capture';
  const passEnvSig = normalizePassEnvSignature(passEnv);
  const wantConfig = { mode, phoneRelay, relay, copyAuth, skipOnboarding, configOverlay, passEnvSig, inspectMain };

  return withEnsureLock(root, targetName, async () => {
    await sweep(root, { devProfileDir });
    let currentCoreStamp = coreSourceStamp ?? null;
    let coreStaleWarning = null;
    if (!currentCoreStamp && coreSourceStamp === undefined) {
      const resolved = resolveDevCore(process.env, {
        checkFreshness: true,
        requireFreshCore,
      });
      coreStaleWarning = resolved.staleWarning;
      if (resolved.binary && existsSync(resolved.binary)) {
        const st = statSync(resolved.binary);
        currentCoreStamp = { path: resolve(resolved.binary), size: st.size, mtimeMs: st.mtimeMs };
      }
    }

    if (!foreground) {
      const leases = await readLeases(root);
      const ownLeases = leases
        .filter((lease) => leaseBelongsToSession(lease, session) && !leaseIsStale(lease))
        .sort((a, b) => (a.name === targetName ? -1 : b.name === targetName ? 1 : 0));

      for (const lease of ownLeases) {
        if (
          configMatches(lease, wantConfig) &&
          sourcesAreFresh(lease, { mode, phoneRelay, currentCoreStamp, checkBuildInputs })
        ) {
          const touched = await querySupervisor(lease, '/touch', { method: 'POST' });
          if (touched?.ok) {
            if (coreStaleWarning) console.error(`Warning: ${coreStaleWarning.message}`);
            return formatLeaseInfo(
              { ...lease, leasePath: leasePath(root, lease.name) },
              { reused: true, status: touched, coreStaleWarning }
            );
          }
        }
      }

      // If this session already has an outdated or differently-configured live instance under `targetName`,
      // stop it cleanly before rebuilding so one session never piles up multiple instances.
      const existingSameName = ownLeases.find((lease) => lease.name === targetName);
      if (existingSameName) {
        const stopped = await stopInstance(root, existingSameName, { devProfileDir });
        if (stopped.unsaved) {
          throw new Error(`Could not replace outdated instance "${targetName}": ${stopped.unsaved}`);
        }
      }
    }

    const info = await startFn({
      name: targetName,
      ttlMs,
      idleMs,
      copyAuth,
      skipOnboarding,
      timeoutMs,
      root,
      relay,
      phoneRelay,
      hmr,
      requireFreshCore,
      devProfileDir,
      configOverlay,
      passEnv,
      inspectMain,
      ownerPid: session.ownerPid,
      foreground,
      caller: session,
    });
    return { ...info, reused: false };
  });
}

export async function startInstance({
  name,
  ttlMs = DEFAULT_TTL_MS,
  idleMs = DEFAULT_IDLE_MS,
  copyAuth = false,
  skipOnboarding = true,
  timeoutMs = DEFAULT_START_TIMEOUT_MS,
  root = isolatedRoot(),
  relay = 'off',
  phoneRelay = false,
  hmr = false,
  requireFreshCore = false,
  devProfileDir = persistentDevProfileDir('default'),
  configOverlay = null,
  passEnv = [],
  inspectMain = null,
  ownerPid,
  foreground = false,
  caller,
}) {
  if (relay !== 'off' && phoneRelay) {
    throw new Error('Use either --relay <url> or --phone-relay, not both.');
  }
  if (relay !== 'off' && !LOOPBACK_RELAY.test(relay))
    throw new Error('--relay must be a ws://127.0.0.1:<port> or ws://localhost:<port> URL.');
  await sweep(root, { devProfileDir });
  const lease = await acquireLease(root, name, { ttlMs, devProfileDir });
  let current = lease;
  try {
    const { cdpPort, rendererPort } = await allocatePorts(root, name);
    const instanceDir = join(instancesDir(root), `${name}-${randomBytes(3).toString('hex')}`);
    const profile = join(instanceDir, 'profile');
    const mode = hmr ? 'hmr' : 'capture';
    const session =
      caller ?? resolveCallerSession(process.env, { processes: listProcesses(), selfPid: process.pid, ownerPid });
    const controlToken = randomBytes(24).toString('hex');
    const passEnvSig = normalizePassEnvSignature(passEnv);
    const instanceConfig = {
      mode,
      phoneRelay,
      relay,
      copyAuth,
      skipOnboarding,
      configOverlay: configOverlay ? resolve(configOverlay) : null,
      passEnvSig,
      inspectMain,
    };
    current = {
      ...lease,
      cdpPort,
      rendererPort,
      instanceDir,
      profile,
      mode,
      copyAuth,
      idleMs,
      lastUsedAt: lease.startedAt,
      ownerPid: session.ownerPid,
      sessionId: session.sessionId,
      sessionDir: session.sessionDir,
      controlToken,
      instanceConfig,
      authCarry: null,
    };
    // Lease first, directory second: a concurrent sweep never sees an unowned directory.
    await replaceJson(leasePath(root, name), current);
    await mkdir(instanceDir, { recursive: true });
    const appDir = await prepareAppDir(instanceDir);
    const env = await instanceEnv({ instanceDir, cdpPort, rendererPort, appDir, relay });
    applyPassEnv(env, passEnv);
    const holder = { root: resolve(root), name, startedAt: lease.startedAt };
    const kept = await seedInstanceAuth(env.EASYHUB_DATA_DIR, { devProfileDir, ttlMs, holder, copyAuth });
    const { copied: copiedAuth, carried: carriedAuth, heldBy: keptAuthHeldBy } = kept;
    current = { ...current, authCarry: { seeded: kept.seeded } };
    await replaceJson(leasePath(root, name), current);
    if (keptAuthHeldBy) console.error(`Started without the kept sign-ins: ${keptAuthHeldBy}.`);
    if (copyAuth || skipOnboarding) {
      await seedReadyConfig(env.EASYHUB_DATA_DIR, {
        withRoutes: copyAuth,
        skipOnboarding,
        devDataDir: join(devProfileDir, 'data'),
      });
    }
    await restoreProviderConfig(env.EASYHUB_DATA_DIR, kept.providerConfigs, kept.developerOptions);
    if (configOverlay) await applyConfigOverlay(env.EASYHUB_DATA_DIR, configOverlay);
    const { binary: resolvedCore, staleWarning: coreStaleWarning } = resolveDevCore(env, {
      checkFreshness: true,
      requireFreshCore,
    });
    if (coreStaleWarning) console.error(`Warning: ${coreStaleWarning.message}`);
    if (resolvedCore) env.EASYHUBD_BIN = resolvedCore;
    const sourceCoreBinary = assertCoreBinary(env);
    assertSupportedUnitPlatform();
    const { stagedExe: coreBinary, sourceStamp: coreSourceStamp } = await stageInstanceCore({
      sourceExe: sourceCoreBinary,
      instanceDir,
    });
    env.EASYHUBD_BIN = coreBinary;
    // Source checkouts prefer native/*/target/release over the pinned download;
    // never launch against a binary older than its sources.
    await refreshStaleLocalBinaries();
    await buildWindowLibrary();
    await buildMainNativeModule();
    // Electron 42+ has no install script; electron-vite only reads path.txt, so
    // download the binary on first use and hand it over.
    const electronExecPath = electronBinary();
    env.ELECTRON_EXEC_PATH = electronExecPath;
    const logPath = join(instanceDir, 'launcher.log');
    const buildInputsPath = join(instanceDir, 'build-inputs.json');
    await recordNativeBuildInputs(buildInputsPath);
    if (mode === 'capture') {
      await buildIsolatedDevBundle(appDir, env, { rendererOnly: false, logPath, buildInputsPath });
    } else if (phoneRelay) {
      await buildIsolatedDevBundle(appDir, env, { rendererOnly: true, logPath, buildInputsPath });
    }

    const configPath = join(instanceDir, 'supervisor-config.json');
    await writeFile(
      configPath,
      JSON.stringify(
        {
          root,
          name,
          instanceDir,
          profile,
          appDir,
          desktopDir,
          cdpPort,
          rendererPort,
          mode,
          relayMode: phoneRelay ? 'builtin' : 'off',
          relayUrl: relay,
          idleMs,
          ttlMs,
          ownerPid: session.ownerPid,
          sessionDir: session.sessionDir,
          sessionId: session.sessionId,
          controlToken,
          devProfileDir,
          inspectMain,
          electronExecPath,
          electronViteBin: join(desktopDir, 'node_modules', 'electron-vite', 'bin', 'electron-vite.js'),
          logPath,
          startedAt: lease.startedAt,
          buildInputsPath,
          env,
        },
        null,
        2
      ),
      { mode: 0o600 }
    );

    const { supervisor, ready } = await launchSupervisor(configPath, { foreground, timeoutMs });
    current = {
      ...current,
      pid: ready.appPid,
      appCreated: ready.appCreated ?? getProcessCreationTimeMs(ready.appPid),
      supervisorPid: ready.supervisorPid,
      supervisorCreated: ready.supervisorCreated ?? getProcessCreationTimeMs(ready.supervisorPid),
      controlPort: ready.controlPort,
      relayUrl: ready.relayUrl,
      coreBinary,
      sourceCoreBinary,
      coreSourceStamp,
      buildInputsPath,
      logPath,
      appDir,
    };
    await replaceJson(leasePath(root, name), current);
    const page = await waitForRenderer({ cdpPort, rendererPort, launcher: supervisor, timeoutMs, logPath });
    if (!foreground) supervisor.unref();
    return formatLeaseInfo(
      { ...current, leasePath: leasePath(root, name) },
      { pageUrl: page.url, copiedAuth, carriedAuth, keptAuthHeldBy, reused: false, coreStaleWarning }
    );
  } catch (error) {
    const stopped = await stopInstance(root, current, { devProfileDir }).catch(() => null);
    if (stopped?.unsaved) throw new Error(`${error.message}\nThe instance was not cleaned up: ${stopped.unsaved}`);
    throw error;
  }
}

/** Lists all leased instances with live status, idle deadlines, and process-tree memory usage. */
export async function listInstances(root = isolatedRoot(), { list = () => listProcesses({ withMemory: true }) } = {}) {
  const leases = await readLeases(root);
  const processes = leases.length ? list() : [];
  const byPid = new Map(processes.map((row) => [row.pid, row]));
  const getCreated = (pid) => {
    const row = byPid.get(pid);
    return typeof row?.created === 'number' ? row.created : getProcessCreationTimeMs(pid);
  };
  return Promise.all(
    leases.map(async (lease) => {
      const deadOrReused = leaseIsStale(lease, { alive: (pid) => byPid.has(pid), getCreated });
      const liveStatus = deadOrReused ? null : await querySupervisor(lease, '/status');
      const stale = liveStatus?.ok ? false : deadOrReused;
      const minCreatedAt = lease.startedAt ? Date.parse(lease.startedAt) : undefined;
      const pids = instanceProcessIds(processes, {
        needle: lease.instanceDir && join(lease.instanceDir, sep),
        minCreatedAt: Number.isFinite(minCreatedAt) ? minCreatedAt : undefined,
      });
      const memoryBytes = pids.reduce((sum, pid) => sum + (byPid.get(pid)?.rssBytes ?? 0), 0);
      const { controlToken: _secret, ...safeLease } = lease;
      const lastUsedAt = liveStatus?.lastUsedAt ?? lease.lastUsedAt ?? lease.startedAt;
      return {
        ...safeLease,
        status: stale ? 'stale' : 'running',
        stale,
        mode: lease.mode ?? 'hmr',
        relayUrl: liveStatus?.relayUrl ?? lease.relayUrl ?? 'off',
        lastUsedAt,
        idlePaused: liveStatus?.idlePaused ?? false,
        activeCdpClients: liveStatus?.activeCdpClients ?? 0,
        idleExpiresAt:
          liveStatus?.idleExpiresAt !== undefined
            ? liveStatus.idleExpiresAt
            : Number.isFinite(lease.idleMs) && lease.idleMs > 0
              ? new Date(Date.parse(lastUsedAt) + lease.idleMs).toISOString()
              : null,
        expiresAt: new Date(
          Date.parse(lease.startedAt) + (Number.isFinite(lease.ttlMs) ? lease.ttlMs : DEFAULT_TTL_MS)
        ).toISOString(),
        processCount: pids.length,
        memoryMB: Math.round((memoryBytes / (1024 * 1024)) * 10) / 10,
      };
    })
  );
}

function runProbeScript(scriptPath, args) {
  return new Promise((resolveRun, rejectRun) => {
    let stdout = '';
    let stderr = '';
    const child = spawn(process.execPath, [scriptPath, ...args], {
      cwd: desktopDir,
      stdio: ['ignore', 'pipe', 'pipe'],
      windowsHide: true,
    });
    child.stdout.on('data', (chunk) => {
      stdout += chunk;
    });
    child.stderr.on('data', (chunk) => {
      stderr += chunk;
    });
    child.once('error', rejectRun);
    child.once('exit', (code) => {
      if (code === 0) resolveRun({ stdout: stdout.trim(), stderr: stderr.trim() });
      else rejectRun(new Error(`Capture script exited (${code}): ${stderr || stdout}`));
    });
  });
}

async function main() {
  const argv = process.argv.slice(2);
  if (argv.includes('--help') || argv.includes('-h') || argv[0] === 'help') {
    console.log(HELP_TEXT);
    return;
  }
  const [command = 'start', ...rest] = argv;
  const { values } = parseArgs({
    args: rest,
    options: {
      name: { type: 'string' },
      all: { type: 'boolean', default: false },
      'all-sessions': { type: 'boolean', default: false },
      'copy-auth': { type: 'boolean', default: false },
      onboarding: { type: 'boolean', default: false },
      'ttl-minutes': { type: 'string', default: String(DEFAULT_TTL_MS / 60_000) },
      'idle-minutes': { type: 'string', default: String(DEFAULT_IDLE_MS / 60_000) },
      'timeout-seconds': { type: 'string', default: String(DEFAULT_START_TIMEOUT_MS / 1000) },
      relay: { type: 'string', default: 'off' },
      'phone-relay': { type: 'boolean', default: false },
      hmr: { type: 'boolean', default: false },
      reuse: { type: 'boolean', default: false },
      'require-fresh-core': { type: 'boolean', default: false },
      foreground: { type: 'boolean', default: false },
      'owner-pid': { type: 'string' },
      'config-overlay': { type: 'string' },
      'pass-env': { type: 'string' },
      'inspect-main': { type: 'string' },
      out: { type: 'string' },
      phone: { type: 'boolean', default: false },
      eval: { type: 'string', multiple: true, default: [] },
      url: { type: 'string' },
      width: { type: 'string' },
      height: { type: 'string' },
      scale: { type: 'string' },
      chrome: { type: 'string' },
    },
  });
  const root = isolatedRoot();
  const parseTimingAndOwner = () => {
    const ttlMs = Number(values['ttl-minutes']) * 60_000;
    if (!(ttlMs > 0)) throw new Error('--ttl-minutes must be a positive number.');
    const idleMinutes = Number(values['idle-minutes']);
    if (!Number.isFinite(idleMinutes) || idleMinutes < 0) {
      throw new Error('--idle-minutes must be 0 (disabled) or a positive number.');
    }
    const idleMs = idleMinutes * 60_000;
    const inspectMain = values['inspect-main'] === undefined ? null : Number(values['inspect-main']);
    if (inspectMain !== null && !(Number.isInteger(inspectMain) && inspectMain > 0 && inspectMain < 65536)) {
      throw new Error('--inspect-main must be a port number.');
    }
    const ownerPid =
      values['owner-pid'] === undefined
        ? undefined
        : values['owner-pid'] === 'none'
          ? null
          : Number(values['owner-pid']);
    if (ownerPid !== undefined && ownerPid !== null && !(Number.isInteger(ownerPid) && ownerPid > 0)) {
      throw new Error('--owner-pid must be a positive integer or "none".');
    }
    return { ttlMs, idleMs, inspectMain, ownerPid };
  };

  if (command === 'start' || command === 'ensure') {
    const isEnsure = command === 'ensure' || values.reuse;
    const { ttlMs, idleMs, inspectMain, ownerPid } = parseTimingAndOwner();
    if (!isEnsure) assertName(values.name);
    const runner = isEnsure ? ensureInstance : startInstance;
    const info = await runner({
      ...(values.name ? { name: values.name } : {}),
      ttlMs,
      idleMs,
      copyAuth: values['copy-auth'],
      skipOnboarding: !values.onboarding,
      timeoutMs: Number(values['timeout-seconds']) * 1000,
      root,
      relay: values.relay,
      phoneRelay: values['phone-relay'],
      hmr: values.hmr,
      requireFreshCore: values['require-fresh-core'],
      configOverlay: values['config-overlay'] ?? null,
      passEnv: parsePassEnv(values['pass-env']),
      inspectMain,
      ownerPid,
      foreground: values.foreground,
    });
    console.log(JSON.stringify(info));
    if (!values.foreground) process.exit(0);
    return;
  }
  if (command === 'capture') {
    if (!values.out) throw new Error('capture requires --out <png-file-or-dir>.');
    const { ttlMs, idleMs, inspectMain, ownerPid } = parseTimingAndOwner();
    const info = await ensureInstance({
      ...(values.name ? { name: values.name } : {}),
      ttlMs,
      idleMs,
      copyAuth: values['copy-auth'],
      skipOnboarding: !values.onboarding,
      timeoutMs: Number(values['timeout-seconds']) * 1000,
      root,
      relay: values.relay,
      phoneRelay: values.phone || values['phone-relay'],
      hmr: values.hmr,
      requireFreshCore: values['require-fresh-core'],
      configOverlay: values['config-overlay'] ?? null,
      passEnv: parsePassEnv(values['pass-env']),
      inspectMain,
      ownerPid,
    });
    const warningField = info.coreStaleWarning ? { coreStaleWarning: info.coreStaleWarning } : {};
    if (values.phone) {
      const args = [
        `--port=${info.cdpPort}`,
        `--out=${resolve(values.out)}`,
        ...values.eval.map((file) => `--eval=${file}`),
        ...(values.width ? [`--width=${values.width}`] : []),
        ...(values.height ? [`--height=${values.height}`] : []),
        ...(values.scale ? [`--scale=${values.scale}`] : []),
        ...(values.chrome ? [`--chrome=${values.chrome}`] : []),
      ];
      const { stdout } = await runProbeScript(join(desktopDir, 'scripts', 'probes', 'phone-shot.mjs'), args);
      const result = JSON.parse(
        stdout
          .split(/\r?\n/)
          .reverse()
          .find((line) => line.startsWith('{')) || '{}'
      );
      console.log(JSON.stringify({ reused: info.reused, ...warningField, instance: info, capture: result }));
    } else {
      const args = [String(info.cdpPort), resolve(values.out), ...(values.url ? [`--url=${values.url}`] : [])];
      await runProbeScript(join(desktopDir, 'scripts', 'probes', 'dev-window-shot.mjs'), args);
      console.log(JSON.stringify({ reused: info.reused, ...warningField, instance: info, out: resolve(values.out) }));
    }
    process.exit(0);
  }
  if (command === 'stop') {
    if (values.all || values['all-sessions']) {
      const leases = await readLeases(root);
      const allSessions = values['all-sessions'];
      const caller = allSessions
        ? null
        : resolveCallerSession(process.env, { processes: listProcesses(), selfPid: process.pid });
      const targets = allSessions ? leases : leases.filter((lease) => leaseBelongsToSession(lease, caller));
      const stopped = [];
      for (const lease of targets) stopped.push(await stopInstance(root, lease));
      console.log(JSON.stringify({ stopped }));
      if (stopped.some((result) => result.remaining.length || !result.removed)) process.exitCode = 1;
      return;
    }
    assertName(values.name);
    const lease = await readJson(leasePath(root, values.name));
    if (!lease) throw new Error(`No isolated instance named "${values.name}".`);
    const result = await stopInstance(root, lease);
    console.log(JSON.stringify(result));
    if (result.remaining.length || !result.removed) process.exitCode = 1;
    return;
  }
  if (command === 'sweep') {
    const results = await sweep(root, {
      all: values.all || values['all-sessions'],
      allSessions: values['all-sessions'],
    });
    console.log(JSON.stringify({ swept: results }));
    if (results.some((result) => result.remaining.length || !result.removed)) process.exitCode = 1;
    return;
  }
  if (command === 'list') {
    console.log(JSON.stringify(await listInstances(root)));
    return;
  }
  throw new Error(`Unknown command "${command}" (start, ensure, capture, stop, sweep, list, help).`);
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  main().catch((error) => {
    console.error(error.message);
    process.exitCode = 1;
  });
}
