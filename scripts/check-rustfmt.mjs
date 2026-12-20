#!/usr/bin/env node
// Local CI-parity Rust formatting wrapper.
// Mirrors `.github/workflows/release-gate.yml`'s `Format check (rustfmt)` step:
// iterates every `native/*/Cargo.lock` workspace plus `scripts/rust-core/tree-helper/Cargo.toml`
// and runs `cargo fmt --all --manifest-path <manifest> [-- --check]`.
//
// Usage:
//   node scripts/check-rustfmt.mjs [--check] [--write|--fix] [--list]
import { spawnSync } from 'node:child_process';
import { existsSync, readdirSync } from 'node:fs';
import { dirname, join, relative, resolve } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

const REPO_ROOT = dirname(dirname(fileURLToPath(import.meta.url)));
const EXTRA_MANIFESTS = ['scripts/rust-core/tree-helper/Cargo.toml'];

export function parseRustfmtArgs(argv) {
  const out = { write: false, list: false };
  for (const arg of argv) {
    if (arg === '--check') out.write = false;
    else if (arg === '--write' || arg === '--fix') out.write = true;
    else if (arg === '--list') out.list = true;
    else throw new Error(`Unknown argument: ${arg}`);
  }
  return out;
}

export function discoverRustfmtManifests(repoRoot = REPO_ROOT) {
  const root = resolve(repoRoot);
  const nativeDir = join(root, 'native');
  if (!existsSync(nativeDir)) {
    throw new Error(`native/ directory not found under ${root}`);
  }

  const manifests = readdirSync(nativeDir, { withFileTypes: true })
    .filter((entry) => entry.isDirectory())
    .map((entry) => entry.name)
    .sort()
    .filter((name) => existsSync(join(nativeDir, name, 'Cargo.lock')))
    .map((name) => join(nativeDir, name, 'Cargo.toml'));

  if (manifests.length === 0) {
    throw new Error(`No native/*/Cargo.lock workspaces found under ${nativeDir}`);
  }

  for (const rel of EXTRA_MANIFESTS) {
    manifests.push(join(root, rel));
  }

  for (const manifest of manifests) {
    if (!existsSync(manifest)) {
      throw new Error(`Expected Cargo manifest not found: ${manifest}`);
    }
  }
  return manifests;
}

export function buildRustfmtCargoArgs(manifestPath, { write = false } = {}) {
  return write
    ? ['fmt', '--all', '--manifest-path', manifestPath]
    : ['fmt', '--all', '--manifest-path', manifestPath, '--', '--check'];
}

export function runCheckRustfmt(argv, options = {}) {
  const args = parseRustfmtArgs(argv);
  const repoRoot = resolve(options.repoRoot ?? REPO_ROOT);
  const spawnFn = options.spawnSync ?? spawnSync;
  const writeOut = options.writeOut ?? ((text) => process.stdout.write(text));
  const writeErr = options.writeErr ?? ((text) => process.stderr.write(text));

  const manifests = discoverRustfmtManifests(repoRoot);
  if (args.list) {
    for (const manifest of manifests) {
      writeOut(`${relative(repoRoot, manifest).replaceAll('\\', '/')}\n`);
    }
    return 0;
  }

  const failed = [];
  for (const manifest of manifests) {
    const rel = relative(repoRoot, manifest).replaceAll('\\', '/');
    const cargoArgs = buildRustfmtCargoArgs(rel, { write: args.write });
    const res = spawnFn('cargo', cargoArgs, {
      cwd: repoRoot,
      stdio: 'inherit',
      windowsHide: true,
    });
    if (res.error) {
      if (res.error.code === 'ENOENT') {
        writeErr('[check:rustfmt] `cargo` was not found on PATH. Install the pinned Rust toolchain via rustup.\n');
        return 1;
      }
      throw new Error(`Failed to launch cargo: ${res.error.message}`);
    }
    if (res.signal) {
      throw new Error(`cargo fmt terminated by signal ${res.signal}`);
    }
    if ((res.status ?? 1) !== 0) {
      failed.push(rel);
    }
  }

  if (failed.length > 0) {
    const action = args.write ? 'format' : 'check';
    writeErr(
      `[check:rustfmt] rustfmt ${action} failed for ${failed.length}/${manifests.length} workspace(s):\n${failed
        .map((m) => `  - ${m}`)
        .join('\n')}\n`
    );
    if (!args.write) {
      writeErr('[check:rustfmt] Run `npm run check:rustfmt -- --write` to format all Rust workspaces.\n');
    }
    return 1;
  }

  writeOut(
    `[check:rustfmt] ok (${manifests.length} Rust workspace${manifests.length === 1 ? '' : 's'} ${
      args.write ? 'formatted' : 'checked'
    }).\n`
  );
  return 0;
}

const invokedPath = process.argv[1] ? pathToFileURL(resolve(process.argv[1])).href : '';
if (invokedPath === import.meta.url) {
  try {
    process.exitCode = runCheckRustfmt(process.argv.slice(2));
  } catch (error) {
    process.stderr.write(`[check:rustfmt] ${error?.message || error}\n`);
    process.exitCode = 1;
  }
}
