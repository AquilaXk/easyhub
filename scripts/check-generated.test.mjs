import assert from 'node:assert/strict';
import { existsSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import test from 'node:test';
import { fileURLToPath } from 'node:url';

import { GENERATED_CHECKS, parseCheckGeneratedArgs, runCheckGenerated } from './check-generated.mjs';

const REPO_ROOT = dirname(dirname(fileURLToPath(import.meta.url)));

test('parseCheckGeneratedArgs accepts --list and rejects unknown flags', () => {
  assert.deepEqual(parseCheckGeneratedArgs([]), { list: false });
  assert.deepEqual(parseCheckGeneratedArgs(['--list']), { list: true });
  assert.throws(() => parseCheckGeneratedArgs(['--unknown']), /Unknown argument/);
});

test('all default generated-check scripts exist in the repository', () => {
  assert.equal(GENERATED_CHECKS.length, 6);
  for (const check of GENERATED_CHECKS) {
    assert.ok(existsSync(join(REPO_ROOT, check.script)), `missing ${check.script}`);
  }
});

test('runCheckGenerated --list prints every check without spawning', () => {
  let out = '';
  let spawned = 0;
  const code = runCheckGenerated(['--list'], {
    spawnSync: () => {
      spawned += 1;
      return { status: 0 };
    },
    writeOut: (text) => {
      out += text;
    },
  });
  assert.equal(code, 0);
  assert.equal(spawned, 0);
  for (const check of GENERATED_CHECKS) {
    assert.match(out, new RegExp(`^${check.id}\\t`, 'm'));
  }
});

test('runCheckGenerated runs every check and reports failing ids with fix hints', () => {
  const dir = mkdtempSync(join(tmpdir(), 'check-generated-test-'));
  try {
    mkdirSync(join(dir, 'scripts'), { recursive: true });
    writeFileSync(join(dir, 'scripts/a.mjs'), '');
    writeFileSync(join(dir, 'scripts/b.mjs'), '');
    const checks = [
      { id: 'first', script: 'scripts/a.mjs', args: ['--check'], fix: 'node scripts/a.mjs' },
      { id: 'second', script: 'scripts/b.mjs', args: [], fix: 'node scripts/b.mjs --write' },
    ];
    const calls = [];
    let out = '';
    let err = '';
    const okCode = runCheckGenerated([], {
      repoRoot: dir,
      checks,
      spawnSync: (cmd, args) => {
        calls.push([cmd, ...args]);
        return { status: 0 };
      },
      writeOut: (text) => {
        out += text;
      },
      writeErr: (text) => {
        err += text;
      },
    });
    assert.equal(okCode, 0);
    assert.equal(calls.length, 2);
    assert.deepEqual(calls[0].slice(1), ['scripts/a.mjs', '--check']);
    assert.deepEqual(calls[1].slice(1), ['scripts/b.mjs']);
    assert.match(out, /ok \(2 checks\)/);
    assert.equal(err, '');

    let failErr = '';
    const failCode = runCheckGenerated([], {
      repoRoot: dir,
      checks,
      spawnSync: (_cmd, args) => ({ status: args[0] === 'scripts/b.mjs' ? 1 : 0 }),
      writeOut: () => {},
      writeErr: (text) => {
        failErr += text;
      },
    });
    assert.equal(failCode, 1);
    assert.match(failErr, /1 check\(s\) failed/);
    assert.match(failErr, /second \(regenerate\/fix: node scripts\/b\.mjs --write\)/);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});
