import assert from 'node:assert/strict';
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import test from 'node:test';

import { buildCargoCheckArgs, parseLintRustArgs, requiredTestFeatures, runLintRust } from './lint-rust.mjs';

test('parseLintRustArgs and buildCargoCheckArgs forward extra cargo flags and preserve default workspace scope', () => {
  assert.deepEqual(parseLintRustArgs(['--dry-run', '-j', '4']), {
    daemonPackage: 'easyhub-app-server-daemon',
    manifestPath: 'native/core/Cargo.toml',
    dryRun: true,
    cargoArgs: ['-j', '4'],
  });
  assert.deepEqual(parseLintRustArgs(['--daemon-package=custom', '--', '-p', 'foo']), {
    daemonPackage: 'custom',
    manifestPath: 'native/core/Cargo.toml',
    dryRun: false,
    cargoArgs: ['-p', 'foo'],
  });

  assert.deepEqual(buildCargoCheckArgs({ cargoArgs: ['-j', '4'], features: ['easyhub-relay/test-support'] }), [
    'check',
    '--manifest-path',
    'Cargo.toml',
    '--locked',
    '--all-targets',
    '--workspace',
    '--features',
    'easyhub-relay/test-support',
    '-j',
    '4',
  ]);
  assert.deepEqual(
    buildCargoCheckArgs({ cargoArgs: ['-p', 'easyhub-relay', '--features', 'foo'], features: ['a/b'] }),
    ['check', '--manifest-path', 'Cargo.toml', '--locked', '--all-targets', '-p', 'easyhub-relay', '--features', 'foo']
  );
});

test('requiredTestFeatures extracts required-features from workspace test targets only', () => {
  const meta = {
    workspace_members: ['a', 'b'],
    packages: [
      {
        id: 'a',
        name: 'easyhub-relay',
        targets: [
          { kind: ['lib'], 'required-features': ['ignored-lib'] },
          { kind: ['test'], 'required-features': ['test-support'] },
          { kind: ['test'], 'required-features': ['test-support'] },
        ],
      },
      {
        id: 'b',
        name: 'easyhub-app-server-daemon',
        targets: [{ kind: ['bin'], 'required-features': ['dev-bin'] }],
      },
      {
        id: 'c',
        name: 'external-dep',
        targets: [{ kind: ['test'], 'required-features': ['nope'] }],
      },
    ],
  };
  assert.deepEqual(requiredTestFeatures(meta), ['easyhub-app-server-daemon/dev-bin', 'easyhub-relay/test-support']);
});

test('runLintRust wires clippy-dispatch env, fails on recorded warnings, and cleans up temp dir', (t) => {
  const dir = mkdtempSync(join(tmpdir(), 'easyhub-lint-rust-test-'));
  t.after(() => rmSync(dir, { recursive: true, force: true }));

  for (const rel of ['native/core/Cargo.toml', 'scripts/ci/clippy-dispatch.rs']) {
    const full = join(dir, rel);
    mkdirSync(dirname(full), { recursive: true });
    writeFileSync(full, '');
  }

  const fakeMeta = JSON.stringify({
    workspace_members: ['daemon', 'dep-lib'],
    packages: [
      {
        id: 'daemon',
        name: 'easyhub-app-server-daemon',
        dependencies: [{ name: 'easyhub-dep', kind: null }],
        targets: [{ kind: ['bin'] }],
      },
      {
        id: 'dep-lib',
        name: 'easyhub-dep',
        dependencies: [],
        targets: [{ kind: ['lib'] }],
      },
    ],
  });

  let capturedEnv = null;
  let capturedArgs = null;
  let okOut = '';
  const okStatus = runLintRust([], {
    repoRoot: dir,
    writeOut: (s) => {
      okOut += s;
    },
    spawnSync: (cmd, args, opts) => {
      if (cmd === 'rustup') return { status: 0, stdout: '/fake/clippy-driver\n', stderr: '' };
      if (cmd === 'cargo' && args[0] === 'metadata') return { status: 0, stdout: fakeMeta, stderr: '' };
      if (cmd === 'rustc') return { status: 0, signal: null };
      if (cmd === 'cargo' && args[0] === 'check') {
        capturedEnv = opts.env;
        capturedArgs = args;
        return { status: 0, signal: null };
      }
      throw new Error(`unexpected command: ${cmd} ${args.join(' ')}`);
    },
  });
  assert.equal(okStatus, 0);
  assert.equal(capturedEnv.EASYHUB_CLIPPY_DRIVER, '/fake/clippy-driver');
  assert.equal(capturedEnv.EASYHUB_CLIPPY_ALL_TARGETS, 'easyhub-app-server-daemon');
  assert.equal(capturedEnv.EASYHUB_CLIPPY_LIB_TARGETS, 'easyhub-dep');
  assert.ok(capturedEnv.RUSTC_WORKSPACE_WRAPPER.includes('clippy-dispatch'));
  assert.deepEqual(capturedArgs, [
    'check',
    '--manifest-path',
    'Cargo.toml',
    '--locked',
    '--all-targets',
    '--workspace',
  ]);
  assert.match(okOut, /0 clippy warnings/);

  // Recorded clippy warnings must fail the command even when cargo check exits 0.
  let warnErr = '';
  const warnStatus = runLintRust([], {
    repoRoot: dir,
    writeErr: (s) => {
      warnErr += s;
    },
    spawnSync: (cmd, args, opts) => {
      if (cmd === 'rustup') return { status: 0, stdout: '/fake/clippy-driver\n', stderr: '' };
      if (cmd === 'cargo' && args[0] === 'metadata') return { status: 0, stdout: fakeMeta, stderr: '' };
      if (cmd === 'rustc') return { status: 0, signal: null };
      if (cmd === 'cargo' && args[0] === 'check') {
        writeFileSync(opts.env.EASYHUB_CLIPPY_WARNINGS_FILE, 'easyhub-dep (easyhub_dep)\neasyhub-dep (easyhub_dep)\n');
        return { status: 0, signal: null };
      }
      throw new Error(`unexpected command: ${cmd}`);
    },
  });
  assert.equal(warnStatus, 1);
  assert.match(warnErr, /clippy reported warnings in 1 crate/);
  assert.match(warnErr, /easyhub-dep \(easyhub_dep\)/);
});
