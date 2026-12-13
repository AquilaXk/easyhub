import { execFileSync, spawn } from 'node:child_process';
import { accessSync, constants, existsSync, readdirSync, readFileSync, realpathSync, statSync } from 'node:fs';
import { copyFile, cp, mkdir, readFile, symlink, writeFile } from 'node:fs/promises';
import { homedir } from 'node:os';
import { basename, delimiter, dirname, join, relative, resolve } from 'node:path';
import { JS_RUNTIME_MANIFEST, OFFICE_TEMPLATES_DIR, ortBinaryDir, stageOfficeTemplates } from '../core-layout.mjs';
import { writeDevInstall } from '../dev-core-install.mjs';
import { createPersistentDevEnv, persistentDevProfileDir } from '../dev-profile.mjs';
import { assertDevFile, devTrustedRoot } from './auth-carry.mjs';
import { desktopDir, isPlainObject, readJson, replaceJson, repoDir, sleep } from './constants.mjs';
import { assertIsolation } from './processes.mjs';

// The onboarding marker version easyhubd writes (native/core/crates/easyhub-core-config/src/workflow/onboarding.rs).
const ONBOARDING_VERSION = 1;
const PASS_ENV_NAME = /^EASYHUBD?_[A-Z0-9_]+$/;

/** The names of a --pass-env value; anything outside the EASYHUB_/EASYHUBD_ prefix is refused. */
export function parsePassEnv(value) {
  const names = String(value ?? '')
    .split(',')
    .map((name) => name.trim())
    .filter(Boolean);
  for (const name of names) {
    if (!PASS_ENV_NAME.test(name)) throw new Error(`--pass-env accepts only EASYHUB_* names (got "${name}").`);
  }
  return [...new Set(names)];
}

/** Copies the named variables of `parent` into `env`. A name the isolation already owns (and sets to another
 *  value) is refused: a pass-through never replaces the instance's stores, relay or ports. A name unset in
 *  `parent` is skipped. */
export function applyPassEnv(env, names, parent = process.env) {
  for (const name of names) {
    if (name in env && env[name] !== parent[name]) {
      throw new Error(`--pass-env cannot override ${name}: the instance isolation sets it.`);
    }
    if (parent[name] !== undefined) env[name] = parent[name];
  }
  return env;
}

/** `overlay` laid over `base`: objects merge key by key at every depth, anything else (arrays included) replaces. */
export function mergeConfigOverlay(base, overlay) {
  const out = isPlainObject(base) ? { ...base } : {};
  for (const [key, value] of Object.entries(overlay)) {
    if (key === '__proto__') continue;
    out[key] = isPlainObject(value) ? mergeConfigOverlay(out[key], value) : value;
  }
  return out;
}

/** Merges the JSON object in `overlayPath` into the instance's config file (the seeded one, or a new one). */
export async function applyConfigOverlay(dataDir, overlayPath) {
  const overlay = JSON.parse(await readFile(resolve(overlayPath), 'utf8'));
  if (!isPlainObject(overlay)) throw new Error('--config-overlay must name a JSON file holding an object.');
  const file = join(dataDir, 'easyhub-config.json');
  const seeded = await readJson(file);
  await writeFile(file, JSON.stringify(mergeConfigOverlay(seeded, overlay), null, 2));
}

/** A ready profile's config: onboarding and the getting-started guide done
 *  (or, with skipOnboarding false, left to run), on top of the kept dev
 *  profile's config (its model routes) when signed in. The source is only read. */
export async function seedReadyConfig(
  dataDir,
  { withRoutes = false, skipOnboarding = true, devDataDir = join(persistentDevProfileDir('default'), 'data') } = {}
) {
  if (withRoutes) {
    await assertDevFile(devTrustedRoot(resolve(devDataDir, '..')), join(devDataDir, 'easyhub-config.json'), {
      optional: true,
    });
  }
  const source = withRoutes ? await readJson(join(devDataDir, 'easyhub-config.json')) : null;
  const config = source && typeof source === 'object' ? source : {};
  const agent = config.agent && typeof config.agent === 'object' ? config.agent : {};
  if (!skipOnboarding) {
    const { onboarding: _done, ...rest } = agent;
    config.agent = rest;
    await writeFile(join(dataDir, 'easyhub-config.json'), JSON.stringify(config, null, 2));
    return;
  }
  config.agent = {
    ...agent,
    onboarding: {
      ...agent.onboarding,
      completed: true,
      version: ONBOARDING_VERSION,
      completedAt: new Date().toISOString(),
      skipped: true,
      starterGuide: { closed: true, welcomed: true, visited: [] },
    },
  };
  await writeFile(join(dataDir, 'easyhub-config.json'), JSON.stringify(config, null, 2));
}

// The unpackaged main resolves the runtime as <appPath>/../../src and helpers as <appPath>/../../native.
// package.json is copied, not linked: a file link needs elevation on Windows (main/ssh/remote-install-payload.ts reads it).
export async function prepareAppDir(instanceDir) {
  const appDir = join(instanceDir, 'app', 'desktop');
  await mkdir(appDir, { recursive: true });
  const linkType = process.platform === 'win32' ? 'junction' : 'dir';
  await copyFile(join(repoDir, 'package.json'), join(instanceDir, 'package.json'));
  await symlink(join(repoDir, 'src'), join(instanceDir, 'src'), linkType);
  await symlink(join(repoDir, 'native'), join(instanceDir, 'native'), linkType);
  await symlink(join(desktopDir, 'node_modules'), join(appDir, 'node_modules'), linkType);
  await symlink(join(desktopDir, 'build'), join(appDir, 'build'), linkType);
  const pkg = JSON.parse(await readFile(join(desktopDir, 'package.json'), 'utf8'));
  await writeFile(
    join(appDir, 'package.json'),
    JSON.stringify(
      { name: pkg.name, version: pkg.version, private: true, type: pkg.type, main: './out/main/index.js' },
      null,
      2
    )
  );
  return appDir;
}

/** The launcher environment: every store inside the instance, relay off, checked before use. */
export async function instanceEnv({ instanceDir, cdpPort, rendererPort, appDir, parent = process.env, relay = 'off' }) {
  const env = await createPersistentDevEnv(parent, join(instanceDir, 'profile'));
  Object.assign(env, {
    EASYHUB_RELAY_URL: relay,
    EASYHUB_DEV_RENDERER_PORT: String(rendererPort),
    EASYHUB_DEV_VITE_CACHE_DIR: join(instanceDir, 'vite-cache'),
    ELECTRON_ENTRY: appDir,
  });
  assertIsolation(env, { instanceDir, cdpPort, rendererPort, parent });
  return env;
}

/** Records the native desktop crate outputs and their Cargo dep-info inputs (`easyhub-main-native`,
 *  and `easyhub-window` on Windows) into `build-inputs.json` so native edits invalidate reuse. */
export async function recordNativeBuildInputs(manifestPath, { repo = repoDir, platform = process.platform } = {}) {
  const crates = ['easyhub-main-native', ...(platform === 'win32' ? ['easyhub-window'] : [])];
  const fold = (p) => (platform === 'win32' ? resolve(p).replaceAll('/', '\\').toLowerCase() : resolve(p));
  const repoPrefix = fold(repo) + (platform === 'win32' ? '\\' : '/');
  const files = {};
  const addFile = (candidate) => {
    try {
      const real = realpathSync(candidate);
      const st = statSync(real);
      if (st.isFile()) files[real] = { size: st.size, mtimeMs: st.mtimeMs };
    } catch {
      // Absent or unreadable.
    }
  };

  for (const crate of crates) {
    const crateDir = join(repo, 'native', crate);
    addFile(join(crateDir, 'Cargo.toml'));
    addFile(join(crateDir, 'Cargo.lock'));
    const releaseDir = join(crateDir, 'target', 'release');
    let entries = [];
    try {
      entries = readdirSync(releaseDir);
    } catch {
      continue;
    }
    for (const entry of entries) {
      if (!entry.endsWith('.d')) continue;
      const depPath = join(releaseDir, entry);
      let text = '';
      try {
        text = readFileSync(depPath, 'utf8');
      } catch {
        continue;
      }
      const colon = text.indexOf(': ');
      if (colon < 0) continue;
      const targetOut = text.slice(0, colon).trim().replaceAll('\\ ', ' ');
      if (targetOut) addFile(targetOut);
      const firstLine = text
        .slice(colon + 2)
        .split(/\r?\n/, 1)[0]
        .trim();
      const deps = firstLine
        .split(/(?<!\\) /)
        .map((item) => item.replaceAll('\\ ', ' '))
        .filter(Boolean);
      for (const dep of deps) {
        if (fold(dep).startsWith(repoPrefix)) addFile(dep);
      }
    }
  }

  await mkdir(dirname(manifestPath), { recursive: true });
  const current = (await readJson(manifestPath).catch(() => null)) ?? {};
  current.native = { files, dirs: {} };
  await replaceJson(manifestPath, current);
  return current.native;
}

/** Verifies every file and glob/public directory actually read by the build (written to `manifestPath`
 *  by the Vite/Rollup build plugin, Cargo native dep-info, and the supervisor's relay module hook). Any edit,
 *  deletion, or new file in a watched directory marks the build stale — no hand-kept source list. */
export function areBuildInputsFresh(
  manifestPath,
  {
    targets = ['main', 'preload', 'renderer'],
    fileExists = existsSync,
    readText = (p) => readFileSync(p, 'utf8'),
    statFile = statSync,
    readDir = readdirSync,
  } = {}
) {
  if (!manifestPath || !fileExists(manifestPath)) {
    return { fresh: false, reason: 'missing-manifest' };
  }
  let manifest;
  try {
    manifest = JSON.parse(readText(manifestPath));
  } catch {
    return { fresh: false, reason: 'invalid-manifest' };
  }
  for (const target of targets) {
    const section = manifest?.[target];
    if (!section?.files || typeof section.files !== 'object') {
      return { fresh: false, reason: `missing-target:${target}` };
    }
    for (const [filePath, recorded] of Object.entries(section.files)) {
      let current;
      try {
        current = statFile(filePath);
      } catch {
        return { fresh: false, reason: 'deleted', changedPath: filePath, target };
      }
      if (!current.isFile() || current.size !== recorded.size || current.mtimeMs !== recorded.mtimeMs) {
        return { fresh: false, reason: 'modified', changedPath: filePath, target };
      }
    }
    for (const [dirPath, recordedEntries] of Object.entries(section.dirs || {})) {
      let currentEntries;
      try {
        currentEntries = [...readDir(dirPath)].sort();
      } catch {
        return { fresh: false, reason: 'dir-deleted', changedPath: dirPath, target };
      }
      if (
        currentEntries.length !== recordedEntries.length ||
        currentEntries.some((entry, index) => entry !== recordedEntries[index])
      ) {
        return { fresh: false, reason: 'dir-changed', changedPath: dirPath, target };
      }
    }
  }
  return { fresh: true };
}

/** Locates cargo-gate.ps1 from explicit env or Cargo's own `rustc-wrapper` config (no hard-coded machine paths). */
export function findCargoGateScript(
  env = process.env,
  {
    platform = process.platform,
    cargoHome = env.CARGO_HOME || join(homedir(), '.cargo'),
    fileExists = existsSync,
    readText = (p) => readFileSync(p, 'utf8'),
  } = {}
) {
  if (platform !== 'win32') return null;
  if (env.EASYHUB_CARGO_GATE && fileExists(env.EASYHUB_CARGO_GATE)) return resolve(env.EASYHUB_CARGO_GATE);
  if (env.EASYHUB_CARGO) {
    const match = /([A-Za-z]:[^"'\s]*cargo-gate\.ps1)/i.exec(env.EASYHUB_CARGO);
    if (match && fileExists(match[1])) return resolve(match[1]);
  }
  const cargoConfig = join(cargoHome, 'config.toml');
  if (fileExists(cargoConfig)) {
    try {
      const text = readText(cargoConfig);
      const match = /^\s*rustc-wrapper\s*=\s*['"]([^'"]+)['"]/m.exec(text);
      if (match) {
        const candidate = join(dirname(match[1]), 'cargo-gate.ps1');
        if (fileExists(candidate)) return resolve(candidate);
      }
    } catch {
      // Ignore unreadable cargo config.
    }
  }
  return null;
}

/** Queries the build gate's own `--placement` output for this checkout's cargo target directory. */
export function queryCargoGateTarget(gatePath, { repo = repoDir, run = execFileSync } = {}) {
  if (!gatePath) return null;
  try {
    const raw = run('pwsh', ['-NoProfile', '-NonInteractive', '-File', gatePath, '--placement'], {
      cwd: repo,
      encoding: 'utf8',
      windowsHide: true,
    });
    const parsed = JSON.parse(raw);
    return typeof parsed?.Target === 'string' && parsed.Target ? resolve(parsed.Target) : null;
  } catch {
    return null;
  }
}

function scanNewerCoreSources(builtMs, repo = repoDir) {
  const coreRoot = join(repo, 'native', 'core');
  const skip = new Set(['node_modules', '.git', 'target']);
  const newer = [];
  const checkFile = (file) => {
    try {
      const info = statSync(file);
      if (info.isFile() && info.mtimeMs > builtMs) newer.push(file);
    } catch {
      // Absent.
    }
  };
  const walk = (dir) => {
    let items;
    try {
      items = readdirSync(dir, { withFileTypes: true });
    } catch {
      return;
    }
    for (const item of items) {
      if (item.isDirectory()) {
        if (skip.has(item.name)) continue;
        walk(join(dir, item.name));
      } else if (item.isFile()) {
        checkFile(join(dir, item.name));
      }
    }
  };
  checkFile(join(coreRoot, 'Cargo.toml'));
  checkFile(join(coreRoot, 'Cargo.lock'));
  walk(join(coreRoot, 'crates'));
  return newer;
}

function formatCoreBuildCommand({ gatePath, platform = process.platform }) {
  if (gatePath && platform === 'win32') {
    return `pwsh -NoProfile -File ${gatePath} build --manifest-path native/core/Cargo.toml -p easyhub-cli --bin easyhubd`;
  }
  return 'cargo build --manifest-path native/core/Cargo.toml -p easyhub-cli --bin easyhubd';
}

/** Checks a dev `easyhubd` binary against cargo's `<bin>.d` dep-info and `native/core` sources.
 *  Returns `null` when up to date, or a structured warning describing the newer sources and build command. */
export function inspectCoreBinaryFreshness(
  binPath,
  { repo = repoDir, gatePath = null, platform = process.platform, checkTree = true } = {}
) {
  const resolvedBin = resolve(binPath);
  const builtMs = statSync(resolvedBin).mtimeMs;
  const buildCommand = formatCoreBuildCommand({ gatePath, platform });
  const depInfo = `${resolvedBin.replace(/\.exe$/i, '')}.d`;
  const fold = (p) => (platform === 'win32' ? resolve(p).replaceAll('/', '\\').toLowerCase() : resolve(p));
  const repoPrefix = fold(repo) + (platform === 'win32' ? '\\' : '/');

  if (existsSync(depInfo)) {
    const text = readFileSync(depInfo, 'utf8');
    const colon = text.indexOf(': ');
    if (colon >= 0) {
      const firstLine = text
        .slice(colon + 2)
        .split(/\r?\n/, 1)[0]
        .trim();
      const sources = firstLine
        .split(/(?<!\\) /)
        .map((entry) => entry.replaceAll('\\ ', ' '))
        .filter(Boolean);
      const foreign = sources.filter((src) => {
        const low = fold(src);
        return (
          (low.includes('\\native\\core\\crates\\') || low.includes('/native/core/crates/')) &&
          !low.startsWith(repoPrefix)
        );
      });
      if (foreign.length) {
        const message = `Dev core binary ${resolvedBin} was built from another checkout (${foreign[0]}), not ${repo}. Rebuild with:\n  ${buildCommand}`;
        return {
          binary: resolvedBin,
          reason: 'foreign-checkout',
          newerCount: foreign.length,
          sample: foreign.slice(0, 3),
          buildCommand,
          message,
        };
      }
      const newer = sources.filter(
        (src) => fold(src).startsWith(repoPrefix) && (!existsSync(src) || statSync(src).mtimeMs > builtMs)
      );
      if (newer.length) {
        const sample = newer.slice(0, 3).map((src) => relative(repo, src));
        const message = `Dev core binary ${resolvedBin} is older than ${newer.length} of its sources (e.g. ${sample.join(', ')}). Rebuild with:\n  ${buildCommand}`;
        return {
          binary: resolvedBin,
          reason: 'stale-sources',
          newerCount: newer.length,
          sample,
          buildCommand,
          message,
        };
      }
    }
  }

  if (checkTree && existsSync(join(repo, 'native', 'core', 'crates'))) {
    const newer = scanNewerCoreSources(builtMs, repo);
    if (newer.length) {
      const sample = newer.slice(0, 3).map((src) => relative(repo, src));
      const message = `Dev core binary ${resolvedBin} is older than ${newer.length} core source(s) (e.g. ${sample.join(', ')}). Rebuild with:\n  ${buildCommand}`;
      return {
        binary: resolvedBin,
        reason: 'stale-sources',
        newerCount: newer.length,
        sample,
        buildCommand,
        message,
      };
    }
  }
  return null;
}

/** Throws if `binPath` is older than its Rust core sources (used when `--require-fresh-core` is set). */
export function assertFreshCoreBinary(binPath, options = {}) {
  const warning = inspectCoreBinaryFreshness(binPath, options);
  if (warning) throw new Error(warning.message);
}

/** Resolves a dev-build `easyhubd` binary (taking target placement from cargo-gate's own configuration, never
 *  hard-coding machine paths and never auto-picking `native/core/target/release/easyhubd`).
 *  Returns `{ binary, staleWarning }` by default; throws when `requireFreshCore: true` and the binary is stale. */
export function resolveDevCore(
  env,
  {
    platform = process.platform,
    repo = repoDir,
    gatePath,
    targetDir,
    checkFreshness = true,
    requireFreshCore = false,
    canRun = (path) => {
      try {
        if (!statSync(path).isFile()) return false;
        if (platform !== 'win32') accessSync(path, constants.X_OK);
        return true;
      } catch {
        return false;
      }
    },
  } = {}
) {
  const resolvedGate = gatePath !== undefined ? gatePath : findCargoGateScript(env, { platform });
  if (env.EASYHUBD_BIN) {
    let staleWarning = null;
    if (checkFreshness && canRun(env.EASYHUBD_BIN)) {
      const depInfo = `${resolve(env.EASYHUBD_BIN).replace(/\.exe$/i, '')}.d`;
      if (existsSync(depInfo)) {
        staleWarning = inspectCoreBinaryFreshness(env.EASYHUBD_BIN, {
          repo,
          gatePath: resolvedGate,
          platform,
          checkTree: false,
        });
        if (staleWarning && requireFreshCore) throw new Error(staleWarning.message);
      }
    }
    return { binary: env.EASYHUBD_BIN, staleWarning };
  }
  const exe = platform === 'win32' ? 'easyhubd.exe' : 'easyhubd';
  const gateTarget = targetDir !== undefined ? targetDir : queryCargoGateTarget(resolvedGate, { repo });
  const candidates = [
    ...(gateTarget ? [join(gateTarget, 'debug', exe)] : []),
    ...(env.CARGO_TARGET_DIR ? [join(resolve(env.CARGO_TARGET_DIR), 'debug', exe)] : []),
    join(repo, 'native', 'core', 'target', 'debug', exe),
  ];
  for (const candidate of candidates) {
    if (canRun(candidate)) {
      let staleWarning = null;
      if (checkFreshness) {
        staleWarning = inspectCoreBinaryFreshness(candidate, {
          repo,
          gatePath: resolvedGate,
          platform,
          checkTree: true,
        });
        if (staleWarning && requireFreshCore) throw new Error(staleWarning.message);
      }
      return { binary: candidate, staleWarning };
    }
  }
  return { binary: null, staleWarning: null };
}

export function resolveDevCoreBinary(env, options = {}) {
  return resolveDevCore(env, options).binary;
}

function findOrtLibrary(repo = repoDir, desktop = desktopDir, platform = process.platform, arch = process.arch) {
  const fileName =
    platform === 'win32' ? 'onnxruntime.dll' : platform === 'darwin' ? 'libonnxruntime.1.dylib' : 'libonnxruntime.so.1';
  const sub = join('onnxruntime-node', ortBinaryDir(platform, arch), fileName);
  for (const base of [join(desktop, 'node_modules'), join(repo, 'node_modules')]) {
    const candidate = join(base, sub);
    if (existsSync(candidate)) return candidate;
  }
  return null;
}

/** Stages a per-instance copy of `easyhubd` under `<instanceDir>/core/` (with `js-runtime.json` and Office
 *  templates) so running the instance never locks cargo's target binary and its command line carries `instanceDir`. */
export async function stageInstanceCore({
  sourceExe,
  instanceDir,
  repo = repoDir,
  desktop = desktopDir,
  platform = process.platform,
  arch = process.arch,
}) {
  const resolvedSource = resolve(sourceExe);
  const st = statSync(resolvedSource);
  const coreDir = join(instanceDir, 'core');
  await mkdir(coreDir, { recursive: true });
  const stagedExe = join(coreDir, basename(resolvedSource));
  await copyFile(resolvedSource, stagedExe);

  const sourceDir = dirname(resolvedSource);
  const sourceManifest = join(sourceDir, JS_RUNTIME_MANIFEST);
  if (existsSync(sourceManifest)) {
    await copyFile(sourceManifest, join(coreDir, JS_RUNTIME_MANIFEST));
  } else {
    const ortLibrary = findOrtLibrary(repo, desktop, platform, arch);
    if (ortLibrary) {
      await writeDevInstall({ exe: stagedExe, ortLibrary, packageRoot: repo });
    }
  }

  const sourceTemplates = join(sourceDir, OFFICE_TEMPLATES_DIR);
  const targetTemplates = join(coreDir, OFFICE_TEMPLATES_DIR);
  if (!existsSync(targetTemplates)) {
    if (existsSync(sourceTemplates)) {
      await cp(sourceTemplates, targetTemplates, { recursive: true });
    } else {
      await stageOfficeTemplates(coreDir).catch(() => {});
    }
  }

  return {
    stagedExe,
    sourceStamp: { path: resolvedSource, size: st.size, mtimeMs: st.mtimeMs },
  };
}

/** The core the instance's app will start (src/main/protocol/local-core.ts `coreBinaryPath`): `EASYHUBD_BIN`, else `easyhubd` on
 *  PATH. An instance's profile is new, so no core can already serve it: with no binary it can run, the app builds, opens and
 *  never starts. */
export function assertCoreBinary(
  env,
  {
    platform = process.platform,
    cwd = desktopDir,
    // Windows runs any file it can read; elsewhere a file without the execute bit fails the spawn (EACCES) like a missing one.
    canRun = (path) => {
      try {
        if (!statSync(path).isFile()) return false;
        if (platform !== 'win32') accessSync(path, constants.X_OK);
        return true;
      } catch {
        return false;
      }
    },
  } = {}
) {
  const bin = env.EASYHUBD_BIN || 'easyhubd';
  const names = platform === 'win32' && !/\.[^\\/.]+$/.test(bin) ? [bin, `${bin}.exe`, `${bin}.com`] : [bin];
  const pathKey = Object.keys(env).find((key) => key.toUpperCase() === 'PATH');
  const searched = /[\\/]/.test(bin)
    ? [cwd]
    : [
        ...(platform === 'win32' ? [cwd] : []),
        ...String((pathKey && env[pathKey]) || '')
          .split(delimiter)
          .filter(Boolean),
      ];
  for (const directory of searched) {
    for (const name of names) {
      const candidate = resolve(directory, name);
      if (canRun(candidate)) return candidate;
    }
  }
  throw new Error(
    env.EASYHUBD_BIN
      ? `EASYHUBD_BIN names no file that can be run (${env.EASYHUBD_BIN}): the app could not start its core. Name a built easyhubd and start again.`
      : 'No core to start: EASYHUBD_BIN is not set and PATH has no easyhubd that can be run, so the app could not start its core. ' +
          'Set EASYHUBD_BIN to a built dev easyhubd (laid out by apps/desktop/scripts/dev-core-install.mjs) and start again.'
  );
}

export async function waitForRenderer({ cdpPort, rendererPort, launcher, timeoutMs, logPath }) {
  const deadline = Date.now() + timeoutMs;
  const rendererOrigin = `http://127.0.0.1:${rendererPort}/`;
  while (Date.now() < deadline) {
    if (launcher.exitCode !== null) {
      throw new Error(
        `Instance supervisor exited (${launcher.exitCode}) before the window loaded.\n${logTail(logPath)}`
      );
    }
    try {
      const targets = await fetch(`http://127.0.0.1:${cdpPort}/json/list`, { signal: AbortSignal.timeout(2000) }).then(
        (response) => response.json()
      );
      const page = targets.find((target) => target.type === 'page' && target.url.startsWith(rendererOrigin));
      if (page) return page;
    } catch {
      // CDP is not listening yet.
    }
    await sleep(500);
  }
  throw new Error(
    `The isolated app did not load ${rendererOrigin} on CDP ${cdpPort} within ${timeoutMs / 1000}s.\n${logTail(logPath)}`
  );
}

function logTail(path) {
  try {
    return readFileSync(path, 'utf8').split(/\r?\n/).slice(-30).join('\n');
  } catch {
    return '';
  }
}

/** Builds an unminified development bundle into `<appDir>/out` so Vite and esbuild exit before Electron runs.
 *  When `buildInputsPath` is provided, electron.vite.config.ts records every file read by the build. */
export function buildIsolatedDevBundle(appDir, env, { rendererOnly = false, logPath, buildInputsPath } = {}) {
  const electronViteBin = join(desktopDir, 'node_modules', 'electron-vite', 'bin', 'electron-vite.js');
  return new Promise((resolveBuild, rejectBuild) => {
    const buildEnv = {
      ...env,
      EASYHUB_DEV_UNMINIFIED: '1',
      ...(rendererOnly ? { EASYHUB_ELECTRON_BUILD_TARGETS: 'renderer' } : {}),
      ...(buildInputsPath ? { EASYHUB_BUILD_INPUTS_MANIFEST: buildInputsPath } : {}),
    };
    let output = '';
    const child = spawn(
      process.execPath,
      [electronViteBin, 'build', '--mode', 'development', '--outDir', join(appDir, 'out')],
      { cwd: desktopDir, env: buildEnv, windowsHide: true, stdio: ['ignore', 'pipe', 'pipe'] }
    );
    child.stdout.on('data', (chunk) => {
      output += chunk;
    });
    child.stderr.on('data', (chunk) => {
      output += chunk;
    });
    child.once('error', rejectBuild);
    child.once('exit', (code) => {
      if (logPath && output) {
        writeFile(logPath, output, { flag: 'a' }).catch(() => {});
      }
      if (code === 0) resolveBuild();
      else rejectBuild(new Error(`Isolated dev build failed (exit ${code}).\n${output.slice(-2000)}`));
    });
  });
}
