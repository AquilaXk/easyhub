#!/usr/bin/env node
// Fast parallel dependency setup and worktree bootstrap for EasyHub.
//
// Default (`npm run setup`):
//   Runs `npm ci --prefer-offline --no-audit --no-fund` in parallel across all
//   5 npm packages (., apps/desktop, packages/protocol-client, apps/mobile,
//   apps/relay) with `ONNXRUNTIME_NODE_INSTALL=skip` unless already configured.
//
// Opt-in worktree linking (`--link` or `--link-from <base-checkout>`):
//   Links `node_modules` from a clean base checkout whenever `package-lock.json`
//   hashes match (matching `apps/desktop/electron.vite.config.ts` and
//   `apps/desktop/scripts/dev-linked-assets.ts`), falls back to parallel `npm ci`
//   for any package whose lockfile differs, and copies a fresh
//   `libeasyhub_main_native` release library when its Rust source hashes match.
//
// Usage:
//   node scripts/worktree-setup.mjs [--link | --link-from <dir>] [--force] [--no-copy-native] [--packages <csv>] [--dry-run]
import { spawn, spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import {
  copyFileSync,
  existsSync,
  lstatSync,
  mkdirSync,
  readdirSync,
  readFileSync,
  realpathSync,
  rmSync,
  statSync,
  symlinkSync,
  unlinkSync,
  utimesSync,
} from 'node:fs';
import { dirname, join, relative, resolve } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

const REPO_ROOT = dirname(dirname(fileURLToPath(import.meta.url)));

export const DEFAULT_PACKAGES = Object.freeze([
  '.',
  'apps/desktop',
  'packages/protocol-client',
  'apps/mobile',
  'apps/relay',
]);

// Must stay aligned with `apps/desktop/scripts/build-test-native.mjs`.
const MAIN_NATIVE_SOURCE_ROOTS = Object.freeze([
  'native/easyhub-main-native',
  'native/core/crates/easyhub-browser-rules',
  'native/core/crates/easyhub-js',
  'native/core/vendor/icu_collator',
]);
const MAIN_NATIVE_SOURCE_FILES = Object.freeze(['native/core/Cargo.toml']);
const IGNORED_DIRS = new Set(['dist', 'target', 'node_modules']);

export function mainNativeLibraryName(platform = process.platform) {
  if (platform === 'win32') return 'easyhub_main_native.dll';
  if (platform === 'darwin') return 'libeasyhub_main_native.dylib';
  return 'libeasyhub_main_native.so';
}

export function parseWorktreeSetupArgs(argv) {
  const out = {
    link: false,
    linkFrom: '',
    force: false,
    copyNative: true,
    dryRun: false,
    packages: [...DEFAULT_PACKAGES],
  };
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === '--link') {
      out.link = true;
    } else if (arg === '--link-from') {
      const value = argv[++i];
      if (!value) throw new Error('Missing value for --link-from');
      out.link = true;
      out.linkFrom = value;
    } else if (arg.startsWith('--link-from=')) {
      const value = arg.slice('--link-from='.length);
      if (!value) throw new Error('Missing value for --link-from');
      out.link = true;
      out.linkFrom = value;
    } else if (arg === '--force') {
      out.force = true;
    } else if (arg === '--no-copy-native') {
      out.copyNative = false;
    } else if (arg === '--dry-run') {
      out.dryRun = true;
    } else if (arg === '--packages') {
      const value = argv[++i];
      if (!value) throw new Error('Missing value for --packages');
      out.packages = value
        .split(',')
        .map((entry) => entry.trim())
        .filter(Boolean);
    } else if (arg.startsWith('--packages=')) {
      out.packages = arg
        .slice('--packages='.length)
        .split(',')
        .map((entry) => entry.trim())
        .filter(Boolean);
    } else {
      throw new Error(`Unknown argument: ${arg}`);
    }
  }
  if (out.packages.length === 0) {
    throw new Error('--packages must name at least one package');
  }
  return out;
}

export function sha256File(filePath) {
  if (!existsSync(filePath)) return null;
  return createHash('sha256').update(readFileSync(filePath)).digest('hex');
}

function collectSourceFiles(rootDir, relDir, outFiles) {
  const absDir = join(rootDir, relDir);
  if (!existsSync(absDir)) return;
  const entries = readdirSync(absDir, { withFileTypes: true }).sort((a, b) => a.name.localeCompare(b.name));
  for (const entry of entries) {
    if (IGNORED_DIRS.has(entry.name)) continue;
    const childRel = `${relDir}/${entry.name}`;
    if (entry.isDirectory()) {
      collectSourceFiles(rootDir, childRel, outFiles);
    } else if (entry.isFile()) {
      outFiles.push(childRel);
    }
  }
}

/** Deterministic hash and newest mtime of `easyhub-main-native` Rust build inputs. */
export function mainNativeSourceState(repoRoot) {
  const root = resolve(repoRoot);
  const files = [];
  for (const relRoot of MAIN_NATIVE_SOURCE_ROOTS) {
    collectSourceFiles(root, relRoot, files);
  }
  for (const relFile of MAIN_NATIVE_SOURCE_FILES) {
    if (existsSync(join(root, relFile))) files.push(relFile);
  }
  files.sort();
  if (files.length === 0) return null;

  const hash = createHash('sha256');
  let newestMs = 0;
  for (const rel of files) {
    const abs = join(root, rel);
    const st = statSync(abs);
    if (st.mtimeMs > newestMs) newestMs = st.mtimeMs;
    hash.update(rel);
    hash.update('\0');
    hash.update(readFileSync(abs));
    hash.update('\0');
  }
  return { hash: hash.digest('hex'), newestMs, fileCount: files.length };
}

export function detectPrimaryWorktree(repoRoot, spawnFn = spawnSync) {
  const res = spawnFn('git', ['worktree', 'list', '--porcelain'], {
    cwd: resolve(repoRoot),
    encoding: 'utf8',
    windowsHide: true,
  });
  if (res.status !== 0) return null;
  const selfReal = realpathSync(resolve(repoRoot));
  for (const line of String(res.stdout ?? '').split(/\r?\n/)) {
    if (!line.startsWith('worktree ')) continue;
    const candidate = line.slice('worktree '.length).trim();
    if (!candidate || !existsSync(candidate)) continue;
    try {
      if (realpathSync(candidate) !== selfReal) return resolve(candidate);
    } catch {
      // Ignore unreadable worktree entries.
    }
  }
  return null;
}

export function buildNpmCiSpec(pkgRel, { repoRoot = REPO_ROOT, platform = process.platform, env = process.env } = {}) {
  const npmCmd = platform === 'win32' ? 'npm.cmd' : 'npm';
  const args = ['ci', '--prefer-offline', '--no-audit', '--no-fund'];
  if (pkgRel !== '.') {
    args.push('--prefix', pkgRel);
  }
  const childEnv = {
    ...env,
    ONNXRUNTIME_NODE_INSTALL: env.ONNXRUNTIME_NODE_INSTALL || 'skip',
  };
  return { command: npmCmd, args, cwd: resolve(repoRoot), env: childEnv };
}

export function tryLinkPackageNodeModules({
  pkgRel,
  repoRoot,
  baseRoot,
  force = false,
  dryRun = false,
  platform = process.platform,
}) {
  const targetDir = join(resolve(repoRoot), pkgRel);
  const baseDir = join(resolve(baseRoot), pkgRel);
  const targetModules = join(targetDir, 'node_modules');
  const baseModules = join(baseDir, 'node_modules');

  if (!existsSync(baseModules)) {
    return { linked: false, reason: 'base node_modules missing' };
  }

  const targetLock = sha256File(join(targetDir, 'package-lock.json'));
  const baseLock = sha256File(join(baseDir, 'package-lock.json'));
  if (!targetLock || !baseLock || targetLock !== baseLock) {
    return { linked: false, reason: 'package-lock.json differs' };
  }

  const resolvedBaseModules = realpathSync(baseModules);
  const existing = lstatSync(targetModules, { throwIfNoEntry: false });
  if (existing) {
    if (existing.isSymbolicLink()) {
      try {
        if (realpathSync(targetModules) === resolvedBaseModules) {
          return { linked: true, status: 'already-linked', target: resolvedBaseModules };
        }
      } catch {
        // Broken symlink; replace below.
      }
      if (!dryRun) unlinkSync(targetModules);
    } else if (force) {
      if (!dryRun) rmSync(targetModules, { recursive: true, force: true });
    } else {
      return {
        linked: true,
        status: 'kept-directory',
        reason: 'existing node_modules directory (pass --force to link)',
      };
    }
  }

  if (!dryRun) {
    const linkType = platform === 'win32' ? 'junction' : 'dir';
    symlinkSync(resolvedBaseModules, targetModules, linkType);
  }
  return { linked: true, status: 'linked', target: resolvedBaseModules };
}

export function tryCopyMainNative({
  repoRoot,
  baseRoot,
  dryRun = false,
  platform = process.platform,
  env = process.env,
}) {
  if (env.CARGO_TARGET_DIR) {
    return { copied: false, reason: `CARGO_TARGET_DIR is set (${env.CARGO_TARGET_DIR})` };
  }

  const libName = mainNativeLibraryName(platform);
  const depInfoName = `${libName.slice(0, libName.lastIndexOf('.'))}.d`;
  const baseReleaseDir = join(resolve(baseRoot), 'native', 'easyhub-main-native', 'target', 'release');
  const targetReleaseDir = join(resolve(repoRoot), 'native', 'easyhub-main-native', 'target', 'release');
  const baseLib = join(baseReleaseDir, libName);
  const baseDepInfo = join(baseReleaseDir, depInfoName);

  if (!existsSync(baseLib)) {
    return { copied: false, reason: `base ${libName} not built` };
  }

  const baseState = mainNativeSourceState(baseRoot);
  const targetState = mainNativeSourceState(repoRoot);
  if (!baseState || !targetState) {
    return { copied: false, reason: 'main-native sources missing' };
  }
  if (baseState.hash !== targetState.hash) {
    return { copied: false, reason: 'main-native source hashes differ' };
  }

  const baseCheckedMs = Math.max(
    statSync(baseLib).mtimeMs,
    existsSync(baseDepInfo) ? statSync(baseDepInfo).mtimeMs : 0
  );
  if (baseCheckedMs < baseState.newestMs) {
    return { copied: false, reason: `base ${libName} is stale relative to base sources` };
  }

  const targetLib = join(targetReleaseDir, libName);
  const targetDepInfo = join(targetReleaseDir, depInfoName);
  if (existsSync(targetLib)) {
    const targetCheckedMs = Math.max(
      statSync(targetLib).mtimeMs,
      existsSync(targetDepInfo) ? statSync(targetDepInfo).mtimeMs : 0
    );
    if (targetCheckedMs >= targetState.newestMs) {
      return { copied: false, reason: `target ${libName} is already fresh` };
    }
  }

  if (!dryRun) {
    mkdirSync(targetReleaseDir, { recursive: true });
    copyFileSync(baseLib, targetLib);
    const now = new Date();
    utimesSync(targetLib, now, now);
    if (existsSync(baseDepInfo)) {
      copyFileSync(baseDepInfo, targetDepInfo);
      utimesSync(targetDepInfo, now, now);
    }
  }
  return { copied: true, library: libName, hash: targetState.hash.slice(0, 12) };
}

function runNpmCiAsync(pkgRel, spec, spawnAsync = spawn) {
  const started = Date.now();
  return new Promise((resolvePromise) => {
    const chunks = [];
    const child = spawnAsync(spec.command, spec.args, {
      cwd: spec.cwd,
      env: spec.env,
      shell: process.platform === 'win32',
      windowsHide: true,
      stdio: ['ignore', 'pipe', 'pipe'],
    });
    child.stdout?.on('data', (chunk) => chunks.push(chunk));
    child.stderr?.on('data', (chunk) => chunks.push(chunk));
    child.on('error', (error) => {
      resolvePromise({
        pkg: pkgRel,
        ok: false,
        code: 1,
        ms: Date.now() - started,
        output: `${Buffer.concat(chunks).toString('utf8')}\n${error.message}`,
      });
    });
    child.on('close', (code, signal) => {
      resolvePromise({
        pkg: pkgRel,
        ok: code === 0,
        code: code ?? 1,
        signal,
        ms: Date.now() - started,
        output: Buffer.concat(chunks).toString('utf8'),
      });
    });
  });
}

export async function runWorktreeSetup(argv, options = {}) {
  const started = Date.now();
  const args = parseWorktreeSetupArgs(argv);
  const repoRoot = resolve(options.repoRoot ?? REPO_ROOT);
  const platform = options.platform ?? process.platform;
  const env = options.env ?? process.env;
  const spawnSyncFn = options.spawnSync ?? spawnSync;
  const spawnAsyncFn = options.spawn ?? spawn;
  const writeOut = options.writeOut ?? ((text) => process.stdout.write(text));
  const writeErr = options.writeErr ?? ((text) => process.stderr.write(text));

  let baseRoot = null;
  if (args.link) {
    baseRoot = args.linkFrom ? resolve(repoRoot, args.linkFrom) : detectPrimaryWorktree(repoRoot, spawnSyncFn);
    if (!baseRoot || !existsSync(baseRoot)) {
      writeErr(
        '[setup] --link requires a separate base checkout. Pass `--link-from <path>` or run from a linked git worktree.\n'
      );
      return 1;
    }
    if (realpathSync(baseRoot) === realpathSync(repoRoot)) {
      writeErr(`[setup] --link-from (${baseRoot}) resolves to the current checkout; refusing to self-link.\n`);
      return 1;
    }
    writeOut(`[setup] linking from base checkout: ${baseRoot}\n`);
  }

  const toInstall = [];
  for (const pkgRel of args.packages) {
    if (!existsSync(join(repoRoot, pkgRel, 'package.json'))) {
      writeErr(`[setup] package.json not found for "${pkgRel}"\n`);
      return 1;
    }
    if (baseRoot) {
      const linkResult = tryLinkPackageNodeModules({
        pkgRel,
        repoRoot,
        baseRoot,
        force: args.force,
        dryRun: args.dryRun,
        platform,
      });
      if (linkResult.linked) {
        const label = pkgRel === '.' ? 'root' : pkgRel;
        writeOut(`[setup] ${label}: ${linkResult.status}${linkResult.reason ? ` (${linkResult.reason})` : ''}\n`);
        continue;
      }
      const label = pkgRel === '.' ? 'root' : pkgRel;
      writeOut(`[setup] ${label}: fallback to npm ci (${linkResult.reason})\n`);
    }
    toInstall.push(pkgRel);
  }

  if (toInstall.length > 0) {
    const specs = toInstall.map((pkgRel) => ({
      pkgRel,
      spec: buildNpmCiSpec(pkgRel, { repoRoot, platform, env }),
    }));
    if (args.dryRun) {
      for (const { pkgRel, spec } of specs) {
        writeOut(
          `[setup] dry-run: ONNXRUNTIME_NODE_INSTALL=${spec.env.ONNXRUNTIME_NODE_INSTALL} ${spec.command} ${spec.args.join(' ')} (${pkgRel})\n`
        );
      }
    } else {
      writeOut(`[setup] running parallel npm ci for ${toInstall.length} package(s): ${toInstall.join(', ')}\n`);
      const results = await Promise.all(specs.map(({ pkgRel, spec }) => runNpmCiAsync(pkgRel, spec, spawnAsyncFn)));
      let failed = false;
      for (const result of results) {
        const label = result.pkg === '.' ? 'root' : result.pkg;
        const secs = (result.ms / 1000).toFixed(1);
        if (result.ok) {
          writeOut(`[setup] ok   ${label} (${secs}s)\n`);
        } else {
          failed = true;
          const tail = result.signal ? `signal ${result.signal}` : `exit ${result.code}`;
          writeErr(`[setup] FAIL ${label} (${secs}s, ${tail})\n${result.output}\n`);
        }
      }
      if (failed) return 1;
    }
  }

  if (baseRoot && args.copyNative) {
    const nativeResult = tryCopyMainNative({ repoRoot, baseRoot, dryRun: args.dryRun, platform, env });
    if (nativeResult.copied) {
      writeOut(
        `[setup] native: copied ${nativeResult.library} from ${relative(repoRoot, baseRoot) || baseRoot} (source hash ${nativeResult.hash})\n`
      );
    } else {
      writeOut(`[setup] native: skipped (${nativeResult.reason})\n`);
    }
  }

  writeOut(`[setup] done in ${((Date.now() - started) / 1000).toFixed(1)}s\n`);
  return 0;
}

const invokedPath = process.argv[1] ? pathToFileURL(resolve(process.argv[1])).href : '';
if (invokedPath === import.meta.url) {
  runWorktreeSetup(process.argv.slice(2))
    .then((code) => {
      process.exitCode = code;
    })
    .catch((error) => {
      process.stderr.write(`[setup] ${error?.message || error}\n`);
      process.exitCode = 1;
    });
}
