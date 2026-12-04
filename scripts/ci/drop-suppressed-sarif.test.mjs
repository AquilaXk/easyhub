import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';
import { fileURLToPath } from 'node:url';

import { parse } from 'yaml';

import { dropSuppressed } from './drop-suppressed-sarif.mjs';

const SCRIPT = fileURLToPath(new URL('./drop-suppressed-sarif.mjs', import.meta.url));
const live = { ruleId: 'a.live', suppressions: [] };
const bare = { ruleId: 'a.bare' };
const silenced = { ruleId: 'a.silenced', suppressions: [{ kind: 'inSource' }] };

test('keeps results without suppressions and drops the ones with a nonempty list', () => {
  const log = { version: '2.1.0', runs: [{ tool: { driver: { name: 'Semgrep OSS' } }, results: [live, silenced, bare] }] };
  const out = dropSuppressed(log);
  assert.equal(out.dropped, 1);
  assert.deepEqual(out.log.runs[0].results, [live, bare]);
  assert.equal(out.log.runs[0].tool.driver.name, 'Semgrep OSS');
  assert.equal(log.runs[0].results.length, 3, 'the input is not mutated');
});

test('handles runs without results and logs without runs', () => {
  assert.deepEqual(dropSuppressed({ version: '2.1.0' }).log.runs, []);
  assert.equal(dropSuppressed({ runs: [{ tool: {} }] }).dropped, 0);
});

test('rewrites the file in place and reports the counts', () => {
  const dir = mkdtempSync(join(tmpdir(), 'sarif-'));
  try {
    const path = join(dir, 'r.sarif');
    writeFileSync(path, JSON.stringify({ runs: [{ results: [live, silenced, silenced] }] }));
    const run = spawnSync(process.execPath, [SCRIPT, path], { encoding: 'utf8' });
    assert.equal(run.status, 0, run.stderr);
    assert.match(run.stdout, /dropped 2 suppressed result\(s\), kept 1/);
    assert.deepEqual(JSON.parse(readFileSync(path, 'utf8')).runs[0].results, [live]);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test('exits 2 without a path', () => {
  const run = spawnSync(process.execPath, [SCRIPT], { encoding: 'utf8' });
  assert.equal(run.status, 2);
  assert.match(run.stderr, /usage/);
});

test('security-scan.yml drops the suppressed results before the Semgrep upload', () => {
  const workflow = parse(readFileSync(new URL('../../.github/workflows/security-scan.yml', import.meta.url), 'utf8'));
  const steps = workflow.jobs.semgrep.steps;
  const drop = steps.findIndex((step) => step.run?.includes('drop-suppressed-sarif.mjs semgrep.sarif'));
  const upload = steps.findIndex((step) => step.with?.sarif_file === 'semgrep.sarif');
  assert.ok(drop > 0, 'the drop step exists');
  assert.ok(upload > drop, 'the drop step runs before the upload');
});
