import assert from 'node:assert/strict';
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';

import { formatMissingKnipError, resolveLocalKnipBinary, runAuditUnusedAdvisory } from './audit-unused-advisory.mjs';

test('formatMissingKnipError explains optional install and one-off npx command', () => {
  const msg = formatMissingKnipError();
  assert.match(msg, /not installed/);
  assert.match(msg, /npx --yes knip --config knip\.json --no-exit-code/);
  assert.match(msg, /npm install --no-save knip/);
});

test('runAuditUnusedAdvisory uses local knip when present, falls back to PATH, and prints install hint on ENOENT', (t) => {
  const dir = mkdtempSync(join(tmpdir(), 'easyhub-knip-wrapper-'));
  t.after(() => rmSync(dir, { recursive: true, force: true }));

  // Missing locally and on PATH -> exit 1 with actionable hint.
  let errText = '';
  const missingCode = runAuditUnusedAdvisory([], {
    repoRoot: dir,
    writeErr: (chunk) => {
      errText += chunk;
    },
    spawnSync: (cmd) => {
      assert.equal(cmd, 'knip');
      return { error: Object.assign(new Error('spawn knip ENOENT'), { code: 'ENOENT' }) };
    },
  });
  assert.equal(missingCode, 1);
  assert.match(errText, /npx --yes knip --config knip\.json --no-exit-code/);

  // Present locally -> invokes local binary and forwards extra args.
  const localBin = resolveLocalKnipBinary(dir, process.platform);
  mkdirSync(join(dir, 'node_modules', '.bin'), { recursive: true });
  writeFileSync(localBin, '');

  const calls = [];
  const okCode = runAuditUnusedAdvisory(['--workspace', 'apps/desktop'], {
    repoRoot: dir,
    spawnSync: (cmd, args) => {
      calls.push([cmd, args]);
      return { status: 0, signal: null };
    },
  });
  assert.equal(okCode, 0);
  assert.deepEqual(calls, [[localBin, ['--config', 'knip.json', '--no-exit-code', '--workspace', 'apps/desktop']]]);
});
