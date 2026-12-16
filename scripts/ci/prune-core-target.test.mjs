import assert from 'node:assert/strict';
import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  rmSync,
  unlinkSync,
  writeFileSync,
  realpathSync,
  lstatSync,
  symlinkSync,
} from 'node:fs';
import { tmpdir } from 'node:os';
import { join, dirname, relative } from 'node:path';
import test from 'node:test';
import { fileURLToPath } from 'node:url';

import { pruneTarget, packageNames, workspaceMemberNames } from './prune-core-target.mjs';

const H = '0123456789abcdef';
const target = realpathSync(mkdtempSync(join(tmpdir(), 'prune-core-target-')));
test.after(() => {
  assert.equal(realpathSync(dirname(target)), realpathSync(tmpdir()));
  assert.equal(lstatSync(target).isSymbolicLink(), false);
  rmSync(target, { recursive: true, force: true });
});

function put(path, size = 10) {
  const full = join(target, path);
  assert.ok(!relative(target, full).startsWith('..'));
  mkdirSync(join(full, '..'), { recursive: true });
  writeFileSync(full, 'x'.repeat(size));
}

// Third-party dependencies: kept. The workspace's own crates, test and binary executables, build state: removed.
const KEPT = [
  `debug/deps/libserde-${H}.rlib`,
  `debug/deps/libserde-${H}.rmeta`,
  `debug/deps/serde-${H}.d`,
  `debug/deps/libserde_derive-${H}.so`,
  `debug/deps/libtokio_macros-${H}.dylib`,
  `debug/deps/proc_macro2-${H}.dll`,
  `debug/.fingerprint/serde-${H}/lib-serde.json`,
  `debug/build/ring-${H}/output`,
];
const REMOVED = [
  `debug/deps/libeasyhub_core-${H}.rlib`,
  `debug/deps/libeasyhub_core-${H}.rmeta`,
  `debug/deps/easyhub_core-${H}.d`,
  `debug/deps/stores-${H}`,
  `debug/deps/it-${H}.exe`,
  `debug/deps/it-${H}.pdb`,
  `debug/.fingerprint/easyhub-core-${H}/lib-easyhub_core.json`,
  `debug/build/easyhub-cli-${H}/output`,
  `debug/incremental/easyhub_core-abc/x`,
  `debug/easyhubd`,
  `debug/easyhubd.exe`,
  `debug/easyhubd.pdb`,
  `debug/easyhubd.d`,
  `nextest/ci/junit.xml`,
];

test('only the third-party dependencies stay, and the removed bytes are counted', () => {
  for (const path of [...KEPT, ...REMOVED]) put(path);
  const removed = pruneTarget({ target, cacheRoot: target, profile: 'debug', packages: ['easyhub-core', 'easyhub-cli'] });
  for (const path of KEPT) assert.ok(existsSync(join(target, path)), `${path} must stay`);
  for (const path of REMOVED) assert.ok(!existsSync(join(target, path)), `${path} must go`);
  assert.equal(removed.bytes, 10 * REMOVED.length - 0);
  assert.ok(removed.entries > 0);
});

test('a target with nothing to remove, or no profile directory, is left alone', () => {
  assert.deepEqual(pruneTarget({ target, cacheRoot: target, profile: 'debug', packages: ['easyhub-core'] }), {
    bytes: 0,
    entries: 0,
  });
  assert.deepEqual(pruneTarget({ target, cacheRoot: target, profile: 'release', packages: ['easyhub-core'] }), {
    bytes: 0,
    entries: 0,
  });
});

test('profile escape, unverified target, and junction descendants are rejected before deletion', () => {
  assert.throws(() => pruneTarget({ target, cacheRoot: target, profile: '../outside', packages: [] }), /profile/);
  assert.throws(() => pruneTarget({ target, profile: 'debug', packages: [] }), /verified CI cache root/);
  put('debug/incremental/must-remain-until-plan-valid');
  const linked = join(target, 'debug', 'examples');
  symlinkSync(join(target, 'debug', 'deps'), linked, process.platform === 'win32' ? 'junction' : 'dir');
  assert.throws(() => pruneTarget({ target, cacheRoot: target, profile: 'debug', packages: [] }), /link or junction/);
  assert.ok(existsSync(join(target, KEPT[0])));
  assert.ok(existsSync(join(target, 'debug/incremental/must-remain-until-plan-valid')));
  assert.throws(
    () => pruneTarget({ target: linked, cacheRoot: linked, profile: 'debug', packages: [] }),
    /link or junction/
  );
  // Remove only the junction itself; no recursive traversal of its target.
  // WHY: Node rmSync refuses a symlink to a directory on macOS (ERR_FS_EISDIR);
  // unlinkSync removes the link itself.
  unlinkSync(linked);
});

test('the CLI splits package names on whitespace, never on the letter s', () => {
  assert.deepEqual(packageNames('easyhub-services  easyhub-spawn\neasyhub-core'), [
    'easyhub-services',
    'easyhub-spawn',
    'easyhub-core',
  ]);
});

test('target-triple and release-relay pruning keep third-party deps and reject invalid triples', () => {
  const triple = 'aarch64-apple-darwin';
  const kept = [
    `${triple}/release/deps/libserde-${H}.rlib`,
    `release/deps/libserde_derive-${H}.dylib`,
    `release-relay/deps/libtokio-${H}.rlib`,
    '.build-stamp',
  ];
  const removedTriple = [
    `${triple}/release/deps/libeasyhub_core-${H}.rlib`,
    `${triple}/release/.fingerprint/easyhub-cli-${H}/bin-easyhubd.json`,
    `${triple}/release/easyhubd`,
    `release/deps/libeasyhub_core-${H}.rlib`,
  ];
  const removedRelay = [
    `release-relay/deps/libeasyhub_relay-${H}.rlib`,
    `release-relay/easyhub-relay`,
  ];
  for (const path of [...kept, ...removedTriple, ...removedRelay]) put(path);

  const tripleResult = pruneTarget({
    target,
    cacheRoot: target,
    profile: 'release',
    triple,
    packages: ['easyhub-core', 'easyhub-cli'],
  });
  assert.equal(tripleResult.bytes, 10 * removedTriple.length);
  for (const path of removedTriple) assert.ok(!existsSync(join(target, path)), `${path} must go`);

  const relayResult = pruneTarget({
    target,
    cacheRoot: target,
    profile: 'release-relay',
    packages: ['easyhub-relay'],
  });
  assert.equal(relayResult.bytes, 10 * removedRelay.length);
  for (const path of removedRelay) assert.ok(!existsSync(join(target, path)), `${path} must go`);
  for (const path of kept) assert.ok(existsSync(join(target, path)), `${path} must stay`);

  for (const bad of ['../outside', 'a/b-c', 'X86_64-pc-windows-msvc', '']) {
    assert.throws(
      () => pruneTarget({ target, cacheRoot: target, profile: 'release', triple: bad, packages: [] }),
      /invalid target triple/
    );
  }
});

test('workspaceMemberNames reads all native/core workspace members without invoking cargo', () => {
  const names = workspaceMemberNames(fileURLToPath(new URL('../../native/core/Cargo.toml', import.meta.url)));
  assert.ok(Array.isArray(names) && names.length >= 80);
  for (const required of ['easyhub-cli', 'easyhub-core', 'easyhub-entry', 'easyhub-askpass', 'easyhub-relay']) {
    assert.ok(names.includes(required), `missing ${required}`);
  }
});

test('workspaceMemberNames ignores TOML comments and indented headers', (t) => {
  const root = realpathSync(mkdtempSync(join(tmpdir(), 'prune-core-toml-')));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  mkdirSync(join(root, 'crates/alpha'), { recursive: true });
  writeFileSync(
    join(root, 'Cargo.toml'),
    `[workspace] # root workspace\nmembers = [\n  # "crates/removed-member",\n  "crates/alpha", # active member\n]\n  [workspace.package]\nversion = "0.1.0"\n`
  );
  writeFileSync(
    join(root, 'crates/alpha/Cargo.toml'),
    `[package] # crate\n# name = "commented-out"\nname = "alpha-crate" # real name\n  [dependencies]\nname = "wrong-section"\n`
  );
  assert.deepEqual(workspaceMemberNames(join(root, 'Cargo.toml')), ['alpha-crate']);
});
