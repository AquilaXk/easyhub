#!/usr/bin/env node
// Local CI-parity Rust clippy + plain-stable compile wrapper.
// Mirrors `.github/workflows/release-gate.yml`'s `core-lint` step:
// compiles `scripts/ci/clippy-dispatch.rs`, resolves workspace dependency library
// targets with `scripts/ci/clippy-graph.mjs`, and runs one plain-stable
// `cargo check --locked --all-targets` pass that lints the daemon (all targets)
// and its workspace dependency libraries/build scripts through `clippy-driver`
// while compiling all other workspace targets through plain `rustc`.
//
// Usage:
//   node scripts/lint-rust.mjs [--daemon-package <pkg>] [--manifest-path <Cargo.toml>] [--skip-feature-drift] [--dry-run] [-- <cargo args...>]
import { spawnSync } from 'node:child_process';
import { existsSync, mkdtempSync, readFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

import { clippyDepPackages } from './ci/clippy-graph.mjs';

const REPO_ROOT = dirname(dirname(fileURLToPath(import.meta.url)));
const DEFAULT_DAEMON_PACKAGE = 'easyhub-app-server-daemon';
const DEFAULT_MANIFEST = 'native/core/Cargo.toml';

export function parseLintRustArgs(argv) {
  const out = {
    daemonPackage: DEFAULT_DAEMON_PACKAGE,
    manifestPath: DEFAULT_MANIFEST,
    dryRun: false,
    skipFeatureDrift: false,
    cargoArgs: [],
  };
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === '--') {
      out.cargoArgs.push(...argv.slice(i + 1));
      break;
    }
    if (arg === '--dry-run') {
      out.dryRun = true;
    } else if (arg === '--skip-feature-drift') {
      out.skipFeatureDrift = true;
    } else if (arg === '--daemon-package') {
      const value = argv[++i];
      if (!value) throw new Error('Missing value for --daemon-package');
      out.daemonPackage = value;
    } else if (arg.startsWith('--daemon-package=')) {
      out.daemonPackage = arg.slice('--daemon-package='.length);
    } else if (arg === '--manifest-path') {
      const value = argv[++i];
      if (!value) throw new Error('Missing value for --manifest-path');
      out.manifestPath = value;
    } else if (arg.startsWith('--manifest-path=')) {
      out.manifestPath = arg.slice('--manifest-path='.length);
    } else {
      out.cargoArgs.push(arg);
    }
  }
  return out;
}

/** Extracts explicit `-p` / `--package` names from forwarded cargo args; returns null when workspace-scoped. */
export function selectedPackagesFromCargoArgs(cargoArgs = []) {
  if (cargoArgs.includes('--workspace')) return null;
  const selected = [];
  for (let i = 0; i < cargoArgs.length; i += 1) {
    const arg = cargoArgs[i];
    if (arg === '-p' || arg === '--package') {
      const value = cargoArgs[i + 1];
      if (value) {
        selected.push(value);
        i += 1;
      }
    } else if (arg.startsWith('--package=')) {
      const value = arg.slice('--package='.length);
      if (value) selected.push(value);
    }
  }
  return selected.length > 0 ? selected : null;
}

/** Collects test-target `required-features` (same rule as scripts/ci/core-select.mjs). */
export function requiredTestFeatures(meta, selectedNames = null) {
  const memberIds = Array.isArray(meta.workspace_members) ? new Set(meta.workspace_members) : null;
  const members = (meta.packages ?? []).filter((pkg) => !memberIds || memberIds.has(pkg.id));
  const wanted = selectedNames ? new Set(selectedNames) : null;
  const features = [];
  for (const pkg of members) {
    if (wanted && !wanted.has(pkg.name)) continue;
    const seen = new Set();
    for (const target of pkg.targets ?? []) {
      const isTestTarget = (target.kind ?? []).some((k) => k === 'test' || k === 'bin' || k === 'example');
      if (!isTestTarget) continue;
      for (const feat of target['required-features'] ?? []) {
        if (!seen.has(feat)) {
          seen.add(feat);
          features.push(`${pkg.name}/${feat}`);
        }
      }
    }
  }
  return features.sort();
}

export function buildCargoCheckArgs({ cargoArgs = [], features = [] } = {}) {
  const hasScope = cargoArgs.some(
    (arg) => arg === '--workspace' || arg === '-p' || arg === '--package' || arg.startsWith('--package=')
  );
  const hasFeatures = cargoArgs.some((arg) => arg === '--features' || arg.startsWith('--features='));
  const args = ['check', '--manifest-path', 'Cargo.toml', '--locked', '--all-targets'];
  if (!hasScope) args.push('--workspace');
  if (!hasFeatures && features.length > 0) {
    args.push('--features', features.join(','));
  }
  args.push(...cargoArgs);
  return args;
}

export function readUniqueWarnings(warningsFile) {
  if (!existsSync(warningsFile)) return [];
  const raw = readFileSync(warningsFile, 'utf8');
  return [
    ...new Set(
      raw
        .split(/\r?\n/)
        .map((line) => line.trim())
        .filter(Boolean)
    ),
  ].sort();
}

export function runLintRust(argv, options = {}) {
  const args = parseLintRustArgs(argv);
  const repoRoot = resolve(options.repoRoot ?? REPO_ROOT);
  const platform = options.platform ?? process.platform;
  const spawnFn = options.spawnSync ?? spawnSync;
  const writeOut = options.writeOut ?? ((text) => process.stdout.write(text));
  const writeErr = options.writeErr ?? ((text) => process.stderr.write(text));

  const manifestAbs = resolve(repoRoot, args.manifestPath);
  const manifestDir = dirname(manifestAbs);
  const dispatchSrc = join(repoRoot, 'scripts', 'ci', 'clippy-dispatch.rs');

  if (!existsSync(manifestAbs)) {
    throw new Error(`Cargo manifest not found: ${manifestAbs}`);
  }
  if (!existsSync(dispatchSrc)) {
    throw new Error(`clippy-dispatch source not found: ${dispatchSrc}`);
  }

  const clippyWhich = spawnFn('rustup', ['which', 'clippy-driver'], {
    cwd: repoRoot,
    encoding: 'utf8',
    windowsHide: true,
  });
  if (clippyWhich.error) {
    if (clippyWhich.error.code === 'ENOENT') {
      writeErr('[lint:rust] `rustup` was not found on PATH. Install Rust via rustup with the clippy component.\n');
      return 1;
    }
    throw new Error(`Failed to launch rustup: ${clippyWhich.error.message}`);
  }
  const clippyDriver = String(clippyWhich.stdout ?? '').trim();
  if (clippyWhich.status !== 0 || !clippyDriver) {
    writeErr(
      `[lint:rust] \`rustup which clippy-driver\` failed (${(clippyWhich.stderr || 'empty path').trim()}). Install clippy with \`rustup component add clippy\`.\n`
    );
    return 1;
  }

  const metaRes = spawnFn(
    'cargo',
    ['metadata', '--locked', '--no-deps', '--format-version', '1', '--manifest-path', manifestAbs],
    { cwd: manifestDir, encoding: 'utf8', maxBuffer: 1 << 28, windowsHide: true }
  );
  if (metaRes.error) {
    throw new Error(`Failed to launch cargo metadata: ${metaRes.error.message}`);
  }
  if (metaRes.status !== 0) {
    writeErr(`[lint:rust] cargo metadata failed:\n${metaRes.stderr || metaRes.stdout || ''}`);
    return metaRes.status ?? 1;
  }
  const meta = JSON.parse(metaRes.stdout);
  const libTargets = clippyDepPackages(meta, args.daemonPackage);
  if (libTargets.length === 0) {
    throw new Error(`clippy-graph returned an empty lib-target list for ${args.daemonPackage}`);
  }

  const selectedPackages = selectedPackagesFromCargoArgs(args.cargoArgs);
  const features = requiredTestFeatures(meta, selectedPackages);
  const cargoCheckArgs = buildCargoCheckArgs({ cargoArgs: args.cargoArgs, features });

  const featureDriftScript = join(repoRoot, 'scripts', 'rust-core', 'check-test-feature-drift.mjs');
  const checkFeatureDrift =
    !args.skipFeatureDrift && args.manifestPath === DEFAULT_MANIFEST && existsSync(featureDriftScript);

  if (args.dryRun) {
    writeOut(
      `${JSON.stringify(
        {
          cwd: manifestDir,
          command: ['cargo', ...cargoCheckArgs],
          clippyDriver,
          allTargets: args.daemonPackage,
          libTargetsCount: libTargets.length,
          features,
          checkFeatureDrift,
        },
        null,
        2
      )}\n`
    );
    return 0;
  }

  if (checkFeatureDrift) {
    const driftRes = spawnFn(options.nodeBin ?? process.execPath, [featureDriftScript], {
      cwd: repoRoot,
      stdio: 'inherit',
      windowsHide: true,
    });
    if (driftRes.error) {
      throw new Error(`Failed to launch check-test-feature-drift.mjs: ${driftRes.error.message}`);
    }
    if ((driftRes.status ?? 1) !== 0) {
      writeErr('[lint:rust] native/core test-feature drift check failed.\n');
      return driftRes.status ?? 1;
    }
  }

  const workDir = mkdtempSync(join(tmpdir(), 'easyhub-lint-rust-'));
  try {
    const exe = platform === 'win32' ? '.exe' : '';
    const wrapperBin = join(workDir, `clippy-dispatch${exe}`);
    const warningsFile = join(workDir, 'clippy-warnings.log');

    const compileRes = spawnFn('rustc', ['--edition', '2021', '-O', dispatchSrc, '-o', wrapperBin], {
      cwd: repoRoot,
      stdio: 'inherit',
      windowsHide: true,
    });
    if (compileRes.error) {
      throw new Error(`Failed to launch rustc: ${compileRes.error.message}`);
    }
    if ((compileRes.status ?? 1) !== 0) {
      writeErr('[lint:rust] failed to compile scripts/ci/clippy-dispatch.rs\n');
      return compileRes.status ?? 1;
    }

    const env = {
      ...(options.env ?? process.env),
      RUSTC_WORKSPACE_WRAPPER: wrapperBin,
      EASYHUB_CLIPPY_DRIVER: clippyDriver,
      EASYHUB_CLIPPY_ALL_TARGETS: args.daemonPackage,
      EASYHUB_CLIPPY_LIB_TARGETS: libTargets.join(','),
      EASYHUB_CLIPPY_WARNINGS_FILE: warningsFile,
    };

    const checkRes = spawnFn('cargo', cargoCheckArgs, {
      cwd: manifestDir,
      stdio: 'inherit',
      env,
      windowsHide: true,
    });
    if (checkRes.error) {
      throw new Error(`Failed to launch cargo check: ${checkRes.error.message}`);
    }
    if (checkRes.signal) {
      throw new Error(`cargo check terminated by signal ${checkRes.signal}`);
    }

    const warnings = readUniqueWarnings(warningsFile);
    if (warnings.length > 0) {
      writeErr(
        `[lint:rust] clippy reported warnings in ${warnings.length} crate(s):\n${warnings
          .map((w) => `  - ${w}`)
          .join('\n')}\n`
      );
      return checkRes.status && checkRes.status !== 0 ? checkRes.status : 1;
    }
    if ((checkRes.status ?? 1) !== 0) {
      return checkRes.status ?? 1;
    }
    writeOut(`[lint:rust] ok (0 clippy warnings across ${args.daemonPackage} + ${libTargets.length} lib deps).\n`);
    return 0;
  } finally {
    rmSync(workDir, { recursive: true, force: true });
  }
}

const invokedPath = process.argv[1] ? pathToFileURL(resolve(process.argv[1])).href : '';
if (invokedPath === import.meta.url) {
  try {
    process.exitCode = runLintRust(process.argv.slice(2));
  } catch (error) {
    process.stderr.write(`[lint:rust] ${error?.message || error}\n`);
    process.exitCode = 1;
  }
}
