import assert from 'node:assert/strict';
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import test from 'node:test';

import {
  buildRustfmtCargoArgs,
  discoverRustfmtManifests,
  parseRustfmtArgs,
  runCheckRustfmt,
} from './check-rustfmt.mjs';

test('parseRustfmtArgs and buildRustfmtCargoArgs handle check, write, and list flags', () => {
  assert.deepEqual(parseRustfmtArgs([]), { write: false, list: false });
  assert.deepEqual(parseRustfmtArgs(['--check']), { write: false, list: false });
  assert.deepEqual(parseRustfmtArgs(['--write']), { write: true, list: false });
  assert.deepEqual(parseRustfmtArgs(['--fix']), { write: true, list: false });
  assert.deepEqual(parseRustfmtArgs(['--list']), { write: false, list: true });
  assert.throws(() => parseRustfmtArgs(['--unknown']), /Unknown argument/);

  assert.deepEqual(buildRustfmtCargoArgs('native/core/Cargo.toml'), [
    'fmt',
    '--all',
    '--manifest-path',
    'native/core/Cargo.toml',
    '--',
    '--check',
  ]);
  assert.deepEqual(buildRustfmtCargoArgs('native/core/Cargo.toml', { write: true }), [
    'fmt',
    '--all',
    '--manifest-path',
    'native/core/Cargo.toml',
  ]);
});

test('discoverRustfmtManifests matches all 8 native workspaces plus tree-helper in this repository', () => {
  const manifests = discoverRustfmtManifests();
  assert.equal(manifests.length, 9);
  assert.ok(manifests.some((m) => m.replaceAll('\\', '/').endsWith('/native/core/Cargo.toml')));
  assert.ok(manifests.some((m) => m.replaceAll('\\', '/').endsWith('/scripts/rust-core/tree-helper/Cargo.toml')));
});

test('runCheckRustfmt iterates discovered manifests, reports all failures, and handles missing cargo', (t) => {
  const dir = mkdtempSync(join(tmpdir(), 'easyhub-rustfmt-test-'));
  t.after(() => rmSync(dir, { recursive: true, force: true }));

  for (const rel of [
    'native/core/Cargo.lock',
    'native/core/Cargo.toml',
    'native/easyhub-window/Cargo.lock',
    'native/easyhub-window/Cargo.toml',
    'scripts/rust-core/tree-helper/Cargo.toml',
  ]) {
    const full = join(dir, rel);
    mkdirSync(dirname(full), { recursive: true });
    writeFileSync(full, '');
  }

  let listed = '';
  assert.equal(
    runCheckRustfmt(['--list'], {
      repoRoot: dir,
      writeOut: (s) => {
        listed += s;
      },
    }),
    0
  );
  assert.deepEqual(listed.trim().split('\n'), [
    'native/core/Cargo.toml',
    'native/easyhub-window/Cargo.toml',
    'scripts/rust-core/tree-helper/Cargo.toml',
  ]);

  const calls = [];
  let okOut = '';
  assert.equal(
    runCheckRustfmt([], {
      repoRoot: dir,
      writeOut: (s) => {
        okOut += s;
      },
      spawnSync: (cmd, args) => {
        calls.push([cmd, args]);
        return { status: 0, signal: null };
      },
    }),
    0
  );
  assert.equal(calls.length, 3);
  assert.deepEqual(calls[0], ['cargo', ['fmt', '--all', '--manifest-path', 'native/core/Cargo.toml', '--', '--check']]);
  assert.match(okOut, /ok \(3 Rust workspaces checked\)/);

  let failErr = '';
  assert.equal(
    runCheckRustfmt([], {
      repoRoot: dir,
      writeErr: (s) => {
        failErr += s;
      },
      spawnSync: (_cmd, args) => ({
        status: args[3] === 'native/easyhub-window/Cargo.toml' ? 1 : 0,
        signal: null,
      }),
    }),
    1
  );
  assert.match(failErr, /native\/easyhub-window\/Cargo\.toml/);
  assert.match(failErr, /--write/);

  let enoentErr = '';
  assert.equal(
    runCheckRustfmt([], {
      repoRoot: dir,
      writeErr: (s) => {
        enoentErr += s;
      },
      spawnSync: () => ({ error: Object.assign(new Error('spawn cargo ENOENT'), { code: 'ENOENT' }) }),
    }),
    1
  );
  assert.match(enoentErr, /`cargo` was not found/);
});
