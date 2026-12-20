#!/usr/bin/env node
// Runs Biome (`lint` + `format`) on changed files (or the full tree with `--all`)
// so CI and local pre-push checks reject new lint or formatting drift without
// failing on unrelated pre-existing baseline files.
//
// Usage:
//   node scripts/ci/check-biome.mjs --base <ref> [--head <ref>] [--fetch-base] [--biome-bin <path>]
//   node scripts/ci/check-biome.mjs --working-tree [--base <ref>] [--biome-bin <path>]
//   node scripts/ci/check-biome.mjs --all [--biome-bin <path>]
import { spawnSync } from 'node:child_process';
import { existsSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

const REPO_ROOT = dirname(dirname(dirname(fileURLToPath(import.meta.url))));
const ZERO_SHA = /^0+$/;
const FULL_SHA = /^[0-9a-f]{40}$/i;
const BATCH_SIZE = 200;

export function parseBiomeCheckArgs(argv) {
  const out = {
    all: false,
    base: '',
    head: 'HEAD',
    fetchBase: false,
    workingTree: false,
    biomeBin: '',
  };
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === '--all') {
      out.all = true;
    } else if (arg === '--fetch-base') {
      out.fetchBase = true;
    } else if (arg === '--working-tree') {
      out.workingTree = true;
    } else if (arg === '--base') {
      const value = argv[++i];
      if (value === undefined) throw new Error('Missing value for --base');
      out.base = value.trim();
    } else if (arg.startsWith('--base=')) {
      out.base = arg.slice('--base='.length).trim();
    } else if (arg === '--head') {
      const value = argv[++i];
      if (value === undefined) throw new Error('Missing value for --head');
      out.head = value.trim();
    } else if (arg.startsWith('--head=')) {
      out.head = arg.slice('--head='.length).trim();
    } else if (arg === '--biome-bin') {
      const value = argv[++i];
      if (value === undefined) throw new Error('Missing value for --biome-bin');
      out.biomeBin = value.trim();
    } else if (arg.startsWith('--biome-bin=')) {
      out.biomeBin = arg.slice('--biome-bin='.length).trim();
    } else {
      throw new Error(`Unknown argument: ${arg}`);
    }
  }
  return out;
}

export function resolveBiomeBinary(repoRoot = REPO_ROOT, platform = process.platform) {
  const binName = platform === 'win32' ? 'biome.cmd' : 'biome';
  return join(resolve(repoRoot), 'node_modules', '.bin', binName);
}

export function chunkItems(items, size = BATCH_SIZE) {
  const chunks = [];
  for (let i = 0; i < items.length; i += size) {
    chunks.push(items.slice(i, i + size));
  }
  return chunks;
}

function runGit(args, { cwd, spawnFn = spawnSync }) {
  return spawnFn('git', args, { cwd, encoding: 'utf8', maxBuffer: 64 * 1024 * 1024, windowsHide: true });
}

function hasCommit(ref, opts) {
  if (!ref || ZERO_SHA.test(ref)) return false;
  return runGit(['cat-file', '-e', `${ref}^{commit}`], opts).status === 0;
}

function splitNul(raw) {
  return String(raw ?? '')
    .split('\0')
    .filter(Boolean);
}

export function collectChangedFiles({
  repoRoot = REPO_ROOT,
  base = '',
  head = 'HEAD',
  fetchBase = false,
  workingTree = false,
  spawnFn = spawnSync,
  existsFn = existsSync,
} = {}) {
  const cwd = resolve(repoRoot);
  const gitOpts = { cwd, spawnFn };
  const files = new Set();

  let effectiveBase = base;
  if (!effectiveBase && workingTree) {
    effectiveBase = hasCommit('origin/main', gitOpts) ? 'origin/main' : 'HEAD';
  }

  let baseResolved = false;
  if (effectiveBase && !ZERO_SHA.test(effectiveBase)) {
    if (!hasCommit(effectiveBase, gitOpts) && fetchBase && FULL_SHA.test(effectiveBase)) {
      runGit(['fetch', '--no-tags', '--depth=1', 'origin', effectiveBase], gitOpts);
    }
    if (hasCommit(effectiveBase, gitOpts)) {
      baseResolved = true;
      const diffArgs = workingTree
        ? ['diff', '--diff-filter=ACMR', '--name-only', '-z', effectiveBase]
        : ['diff', '--diff-filter=ACMR', '--name-only', '-z', effectiveBase, head];
      const diff = runGit(diffArgs, gitOpts);
      if (diff.status !== 0) {
        throw new Error(`git ${diffArgs.join(' ')} failed: ${(diff.stderr || diff.stdout || '').trim()}`);
      }
      for (const rel of splitNul(diff.stdout)) files.add(rel);
    }
  }

  if (workingTree) {
    const untracked = runGit(['ls-files', '--others', '--exclude-standard', '-z'], gitOpts);
    if (untracked.status !== 0) {
      throw new Error(`git ls-files failed: ${(untracked.stderr || untracked.stdout || '').trim()}`);
    }
    for (const rel of splitNul(untracked.stdout)) files.add(rel);
  }

  const existing = [...files].filter((rel) => existsFn(join(cwd, rel))).sort();
  return { baseResolved, effectiveBase, files: existing };
}

export function runBiomeCheck(argv, options = {}) {
  const args = parseBiomeCheckArgs(argv);
  const repoRoot = resolve(options.repoRoot ?? REPO_ROOT);
  const platform = options.platform ?? process.platform;
  const spawnFn = options.spawnSync ?? spawnSync;
  const existsFn = options.existsSync ?? existsSync;
  const writeOut = options.writeOut ?? ((text) => process.stdout.write(text));
  const writeErr = options.writeErr ?? ((text) => process.stderr.write(text));

  const biomeBin = args.biomeBin ? resolve(repoRoot, args.biomeBin) : resolveBiomeBinary(repoRoot, platform);
  if (!existsFn(biomeBin)) {
    writeErr(`[biome] missing local binary at ${biomeBin}. Run \`npm ci\` at the repository root first.\n`);
    return 1;
  }

  const invokeBiome = (biomeArgs) => {
    const res = spawnFn(biomeBin, biomeArgs, {
      cwd: repoRoot,
      stdio: 'inherit',
      shell: platform === 'win32',
      windowsHide: true,
    });
    if (res.error) {
      throw new Error(`Failed to run ${biomeBin}: ${res.error.message}`);
    }
    if (res.signal) {
      throw new Error(`biome terminated by signal ${res.signal}`);
    }
    return res.status ?? 1;
  };

  if (args.all) {
    return invokeBiome(['check', '.']);
  }

  const { baseResolved, effectiveBase, files } = collectChangedFiles({
    repoRoot,
    base: args.base,
    head: args.head,
    fetchBase: args.fetchBase,
    workingTree: args.workingTree,
    spawnFn,
    existsFn,
  });

  if (!baseResolved && !args.workingTree) {
    const label = effectiveBase || '(empty)';
    writeOut(`[biome] skipping changed-files check: base ref ${label} is not available in this checkout.\n`);
    return 0;
  }

  if (files.length === 0) {
    writeOut('[biome] no changed files to check.\n');
    return 0;
  }

  let status = 0;
  for (const batch of chunkItems(files)) {
    const code = invokeBiome(['check', '--no-errors-on-unmatched', ...batch]);
    if (code !== 0) status = code;
  }
  return status;
}

const invokedPath = process.argv[1] ? pathToFileURL(resolve(process.argv[1])).href : '';
if (invokedPath === import.meta.url) {
  try {
    process.exitCode = runBiomeCheck(process.argv.slice(2));
  } catch (error) {
    process.stderr.write(`[biome] ${error?.message || error}\n`);
    process.exitCode = 1;
  }
}
