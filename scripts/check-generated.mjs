#!/usr/bin/env node
// Unified check for all Node-runnable generated-code and drift guards:
//   - session method-args (packages/protocol-client/src/actions/method-args.generated.mjs)
//   - desktop ribbon SVG module (apps/desktop/src/shared/easyhub-ribbon.ts)
//   - core login-logo SVG asset (native/core/crates/easyhub-core-api/assets/login-logo.svg)
//   - desktop i18n catalogs and generated native/boot modules
//   - protocol client-input corpus (scripts/collect-client-inputs.mjs --check)
//   - apps/desktop/src/shared/core-src drift against src/
//
// Usage:
//   node scripts/check-generated.mjs [--list]
import { spawnSync } from 'node:child_process';
import { existsSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

const REPO_ROOT = dirname(dirname(fileURLToPath(import.meta.url)));

export const GENERATED_CHECKS = Object.freeze([
  Object.freeze({
    id: 'session-method-args',
    script: 'scripts/gen-session-method-args.mjs',
    args: ['--check'],
    fix: 'node scripts/gen-session-method-args.mjs',
  }),
  Object.freeze({
    id: 'desktop-ribbon-ts',
    script: 'apps/desktop/scripts/generate-ribbon-ts.mjs',
    args: ['--check'],
    fix: 'npm run brand:ribbon --prefix apps/desktop',
  }),
  Object.freeze({
    id: 'core-login-logo',
    script: 'apps/desktop/scripts/generate-login-logo.mjs',
    args: ['--check'],
    fix: 'npm run brand:login --prefix apps/desktop',
  }),
  Object.freeze({
    id: 'desktop-i18n',
    script: 'apps/desktop/scripts/check-i18n.mjs',
    args: [],
    fix: 'npm run i18n:sync --prefix apps/desktop',
  }),
  Object.freeze({
    id: 'client-inputs',
    script: 'scripts/collect-client-inputs.mjs',
    args: ['--check'],
    fix: 'node scripts/collect-client-inputs.mjs --write',
  }),
  Object.freeze({
    id: 'core-src-drift',
    script: 'scripts/check-core-src-drift.mjs',
    args: [],
    fix: 'sync apps/desktop/src/shared/core-src with src/',
  }),
]);

export function parseCheckGeneratedArgs(argv) {
  const out = { list: false };
  for (const arg of argv) {
    if (arg === '--list') out.list = true;
    else throw new Error(`Unknown argument: ${arg}`);
  }
  return out;
}

export function runCheckGenerated(argv = [], options = {}) {
  const args = parseCheckGeneratedArgs(argv);
  const repoRoot = resolve(options.repoRoot ?? REPO_ROOT);
  const checks = options.checks ?? GENERATED_CHECKS;
  const spawnFn = options.spawnSync ?? spawnSync;
  const nodeBin = options.nodeBin ?? process.execPath;
  const writeOut = options.writeOut ?? ((text) => process.stdout.write(text));
  const writeErr = options.writeErr ?? ((text) => process.stderr.write(text));

  if (args.list) {
    for (const check of checks) {
      const cmd = ['node', check.script, ...check.args].join(' ');
      writeOut(`${check.id}\t${cmd}\n`);
    }
    return 0;
  }

  const failed = [];
  for (const check of checks) {
    const scriptPath = join(repoRoot, check.script);
    if (!existsSync(scriptPath)) {
      writeErr(`[check:generated] missing script for ${check.id}: ${check.script}\n`);
      failed.push(check);
      continue;
    }
    writeOut(`[check:generated] ${check.id}: node ${[check.script, ...check.args].join(' ')}\n`);
    const res = spawnFn(nodeBin, [check.script, ...check.args], {
      cwd: repoRoot,
      stdio: 'inherit',
      windowsHide: true,
    });
    if (res.error) {
      writeErr(`[check:generated] ${check.id} failed to start: ${res.error.message}\n`);
      failed.push(check);
      continue;
    }
    if (res.status !== 0) {
      failed.push(check);
    }
  }

  if (failed.length > 0) {
    writeErr(`[check:generated] ${failed.length} check(s) failed:\n`);
    for (const check of failed) {
      writeErr(`  - ${check.id} (regenerate/fix: ${check.fix})\n`);
    }
    return 1;
  }

  writeOut(`[check:generated] ok (${checks.length} checks)\n`);
  return 0;
}

if (process.argv[1] && pathToFileURL(resolve(process.argv[1])).href === import.meta.url) {
  try {
    process.exit(runCheckGenerated(process.argv.slice(2)));
  } catch (error) {
    console.error(`[check:generated] ${error.message}`);
    process.exit(2);
  }
}
