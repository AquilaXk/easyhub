import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';

import { chunkItems, collectChangedFiles, parseBiomeCheckArgs, runBiomeCheck } from './check-biome.mjs';

test('parseBiomeCheckArgs parses flags and rejects unknown or missing values', () => {
  assert.deepEqual(parseBiomeCheckArgs(['--base', 'abc123', '--head=HEAD', '--fetch-base', '--biome-bin=/tmp/biome']), {
    all: false,
    base: 'abc123',
    head: 'HEAD',
    fetchBase: true,
    workingTree: false,
    biomeBin: '/tmp/biome',
  });
  assert.deepEqual(parseBiomeCheckArgs(['--working-tree', '--base=origin/main']), {
    all: false,
    base: 'origin/main',
    head: 'HEAD',
    fetchBase: false,
    workingTree: true,
    biomeBin: '',
  });
  assert.deepEqual(parseBiomeCheckArgs(['--all']), {
    all: true,
    base: '',
    head: 'HEAD',
    fetchBase: false,
    workingTree: false,
    biomeBin: '',
  });
  assert.throws(() => parseBiomeCheckArgs(['--base']), /Missing value for --base/);
  assert.throws(() => parseBiomeCheckArgs(['--bogus']), /Unknown argument/);
});

test('chunkItems splits lists without losing entries', () => {
  assert.deepEqual(chunkItems(['a', 'b', 'c', 'd', 'e'], 2), [['a', 'b'], ['c', 'd'], ['e']]);
  assert.deepEqual(chunkItems([], 2), []);
});

test('collectChangedFiles finds committed and working-tree changes in a real git repo', (t) => {
  const dir = mkdtempSync(join(tmpdir(), 'easyhub-biome-check-'));
  t.after(() => rmSync(dir, { recursive: true, force: true }));

  const git = (...args) => {
    const res = spawnSync('git', args, { cwd: dir, encoding: 'utf8' });
    assert.equal(res.status, 0, `git ${args.join(' ')} failed: ${res.stderr}`);
    return res.stdout.trim();
  };

  git('init');
  git('config', 'user.email', 'test@example.com');
  git('config', 'user.name', 'Test');

  writeFileSync(join(dir, 'a.mjs'), 'export const a = 1;\n');
  writeFileSync(join(dir, 'b.mjs'), 'export const b = 2;\n');
  git('add', 'a.mjs', 'b.mjs');
  git('commit', '-m', 'init');
  const baseSha = git('rev-parse', 'HEAD');

  writeFileSync(join(dir, 'a.mjs'), 'export const a = 10;\n');
  rmSync(join(dir, 'b.mjs'));
  git('add', 'a.mjs');
  git('rm', 'b.mjs');
  git('commit', '-m', 'edit a and delete b');

  const committed = collectChangedFiles({ repoRoot: dir, base: baseSha, head: 'HEAD' });
  assert.equal(committed.baseResolved, true);
  assert.deepEqual(committed.files, ['a.mjs']);

  writeFileSync(join(dir, 'c.mjs'), 'export const c = 3;\n');
  const wt = collectChangedFiles({ repoRoot: dir, base: baseSha, workingTree: true });
  assert.deepEqual(wt.files, ['a.mjs', 'c.mjs']);
});

test('runBiomeCheck fails closed when local biome is missing and skips cleanly when base is zero SHA', (t) => {
  const dir = mkdtempSync(join(tmpdir(), 'easyhub-biome-run-'));
  t.after(() => rmSync(dir, { recursive: true, force: true }));

  let errText = '';
  const missingCode = runBiomeCheck(['--all'], {
    repoRoot: dir,
    writeErr: (s) => {
      errText += s;
    },
  });
  assert.equal(missingCode, 1);
  assert.match(errText, /missing local binary/);

  const binDir = join(dir, 'node_modules', '.bin');
  mkdirSync(binDir, { recursive: true });
  const binName = process.platform === 'win32' ? 'biome.cmd' : 'biome';
  writeFileSync(join(binDir, binName), '');

  let outText = '';
  const zeroCode = runBiomeCheck(['--base', '0000000000000000000000000000000000000000'], {
    repoRoot: dir,
    writeOut: (s) => {
      outText += s;
    },
    spawnSync: () => ({ status: 0, stdout: '', stderr: '' }),
  });
  assert.equal(zeroCode, 0);
  assert.match(outText, /skipping changed-files check/);

  const calls = [];
  const allCode = runBiomeCheck(['--all'], {
    repoRoot: dir,
    spawnSync: (cmd, args) => {
      calls.push([cmd, args]);
      return { status: 0, signal: null };
    },
  });
  assert.equal(allCode, 0);
  assert.equal(calls.length, 1);
  assert.deepEqual(calls[0][1], ['check', '.']);
});
