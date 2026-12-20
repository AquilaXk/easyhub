import assert from 'node:assert/strict';
import { EventEmitter } from 'node:events';
import {
  lstatSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  realpathSync,
  rmSync,
  utimesSync,
  writeFileSync,
} from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';

import {
  buildNpmCiSpec,
  mainNativeLibraryName,
  mainNativeSourceState,
  parseWorktreeSetupArgs,
  runWorktreeSetup,
  tryCopyMainNative,
  tryLinkPackageNodeModules,
} from './worktree-setup.mjs';

function writeTree(root, files) {
  for (const [rel, content] of Object.entries(files)) {
    const full = join(root, rel);
    mkdirSync(join(full, '..'), { recursive: true });
    writeFileSync(full, content);
  }
}

test('parseWorktreeSetupArgs and buildNpmCiSpec parse options and configure fast offline npm ci', () => {
  assert.deepEqual(parseWorktreeSetupArgs([]), {
    link: false,
    linkFrom: '',
    force: false,
    copyNative: true,
    dryRun: false,
    packages: ['.', 'apps/desktop', 'packages/protocol-client', 'apps/mobile', 'apps/relay'],
  });
  assert.deepEqual(
    parseWorktreeSetupArgs(['--link-from=/base', '--force', '--no-copy-native', '--packages=.,apps/relay']),
    {
      link: true,
      linkFrom: '/base',
      force: true,
      copyNative: false,
      dryRun: false,
      packages: ['.', 'apps/relay'],
    }
  );
  assert.throws(() => parseWorktreeSetupArgs(['--bogus']), /Unknown argument/);

  const rootSpec = buildNpmCiSpec('.', { repoRoot: '/repo', platform: 'darwin', env: {} });
  assert.equal(rootSpec.command, 'npm');
  assert.deepEqual(rootSpec.args, ['ci', '--prefer-offline', '--no-audit', '--no-fund']);
  assert.equal(rootSpec.env.ONNXRUNTIME_NODE_INSTALL, 'skip');

  const desktopSpec = buildNpmCiSpec('apps/desktop', {
    repoRoot: '/repo',
    platform: 'linux',
    env: { ONNXRUNTIME_NODE_INSTALL: 'force' },
  });
  assert.deepEqual(desktopSpec.args, ['ci', '--prefer-offline', '--no-audit', '--no-fund', '--prefix', 'apps/desktop']);
  assert.equal(desktopSpec.env.ONNXRUNTIME_NODE_INSTALL, 'force');
});

test('tryLinkPackageNodeModules links when lockfiles match and falls back when lockfiles differ', (t) => {
  const base = mkdtempSync(join(tmpdir(), 'easyhub-wt-base-'));
  const wt = mkdtempSync(join(tmpdir(), 'easyhub-wt-target-'));
  t.after(() => {
    rmSync(wt, { recursive: true, force: true });
    rmSync(base, { recursive: true, force: true });
  });

  writeTree(base, {
    'package.json': '{"name":"root"}',
    'package-lock.json': '{"lockfileVersion":3,"packages":{"a":1}}',
    'node_modules/.marker': 'ok',
    'apps/relay/package.json': '{"name":"relay"}',
    'apps/relay/package-lock.json': '{"lockfileVersion":3,"packages":{"r":1}}',
    'apps/relay/node_modules/.marker': 'relay-ok',
  });
  writeTree(wt, {
    'package.json': '{"name":"root"}',
    'package-lock.json': '{"lockfileVersion":3,"packages":{"a":1}}',
    'apps/relay/package.json': '{"name":"relay"}',
    'apps/relay/package-lock.json': '{"lockfileVersion":3,"packages":{"r":2}}',
  });

  const matched = tryLinkPackageNodeModules({ pkgRel: '.', repoRoot: wt, baseRoot: base });
  assert.equal(matched.linked, true);
  assert.equal(matched.status, 'linked');
  assert.equal(lstatSync(join(wt, 'node_modules')).isSymbolicLink(), true);
  assert.equal(realpathSync(join(wt, 'node_modules')), realpathSync(join(base, 'node_modules')));

  // Re-running is idempotent.
  const again = tryLinkPackageNodeModules({ pkgRel: '.', repoRoot: wt, baseRoot: base });
  assert.equal(again.linked, true);
  assert.equal(again.status, 'already-linked');

  // Lockfile mismatch refuses linking so caller falls back to npm ci.
  const mismatched = tryLinkPackageNodeModules({ pkgRel: 'apps/relay', repoRoot: wt, baseRoot: base });
  assert.equal(mismatched.linked, false);
  assert.match(mismatched.reason, /differs/);
});

test('tryCopyMainNative copies fresh library when source hashes match and skips on hash drift or stale binary', (t) => {
  const base = mkdtempSync(join(tmpdir(), 'easyhub-native-base-'));
  const wt = mkdtempSync(join(tmpdir(), 'easyhub-native-wt-'));
  t.after(() => {
    rmSync(wt, { recursive: true, force: true });
    rmSync(base, { recursive: true, force: true });
  });

  const sharedSources = {
    'native/easyhub-main-native/src/lib.rs': 'pub fn ok() {}\n',
    'native/core/crates/easyhub-browser-rules/src/lib.rs': 'pub fn rule() {}\n',
    'native/core/crates/easyhub-js/src/lib.rs': 'pub fn js() {}\n',
    'native/core/vendor/icu_collator/src/lib.rs': 'pub fn icu() {}\n',
    'native/core/Cargo.toml': '[workspace]\n',
  };
  writeTree(base, sharedSources);
  writeTree(wt, sharedSources);

  const libName = mainNativeLibraryName(process.platform);
  const baseLib = join(base, 'native', 'easyhub-main-native', 'target', 'release', libName);
  mkdirSync(join(baseLib, '..'), { recursive: true });
  writeFileSync(baseLib, 'NATIVE-BINARY-BYTES');
  const future = new Date(Date.now() + 5_000);
  utimesSync(baseLib, future, future);

  // Skips when CARGO_TARGET_DIR is set.
  const withSharedCargo = tryCopyMainNative({
    repoRoot: wt,
    baseRoot: base,
    env: { CARGO_TARGET_DIR: '/shared/target' },
  });
  assert.equal(withSharedCargo.copied, false);
  assert.match(withSharedCargo.reason, /CARGO_TARGET_DIR/);

  // Copies when source hashes match and binary is fresh.
  const copied = tryCopyMainNative({ repoRoot: wt, baseRoot: base, env: {} });
  assert.equal(copied.copied, true);
  assert.equal(copied.library, libName);
  assert.equal(
    readFileSync(join(wt, 'native', 'easyhub-main-native', 'target', 'release', libName), 'utf8'),
    'NATIVE-BINARY-BYTES'
  );

  // Mutating a worktree Rust source invalidates the hash match.
  writeFileSync(join(wt, 'native/easyhub-main-native/src/lib.rs'), 'pub fn changed() {}\n');
  assert.notEqual(mainNativeSourceState(base).hash, mainNativeSourceState(wt).hash);
  const drifted = tryCopyMainNative({ repoRoot: wt, baseRoot: base, env: {} });
  assert.equal(drifted.copied, false);
  assert.match(drifted.reason, /hashes differ/);
});

test('runWorktreeSetup refuses self-link and runs parallel npm ci for fallback packages', async (t) => {
  const base = mkdtempSync(join(tmpdir(), 'easyhub-setup-base-'));
  const wt = mkdtempSync(join(tmpdir(), 'easyhub-setup-wt-'));
  t.after(() => {
    rmSync(wt, { recursive: true, force: true });
    rmSync(base, { recursive: true, force: true });
  });

  writeTree(base, {
    'package.json': '{"name":"root"}',
    'package-lock.json': '{"lockfileVersion":3,"v":1}',
    'node_modules/.ok': '1',
    'apps/relay/package.json': '{"name":"relay"}',
    'apps/relay/package-lock.json': '{"lockfileVersion":3,"v":1}',
  });
  writeTree(wt, {
    'package.json': '{"name":"root"}',
    'package-lock.json': '{"lockfileVersion":3,"v":1}',
    'apps/relay/package.json': '{"name":"relay"}',
    'apps/relay/package-lock.json': '{"lockfileVersion":3,"v":1}',
  });

  // Self-link fails closed.
  let errText = '';
  const selfCode = await runWorktreeSetup(['--link-from', wt, '--packages', '.'], {
    repoRoot: wt,
    writeErr: (s) => {
      errText += s;
    },
  });
  assert.equal(selfCode, 1);
  assert.match(errText, /refusing to self-link/);

  // Root links, apps/relay falls back to npm ci (base missing apps/relay/node_modules).
  const spawned = [];
  const fakeSpawn = (cmd, args, opts) => {
    spawned.push({ cmd, args, onnx: opts.env.ONNXRUNTIME_NODE_INSTALL });
    const child = new EventEmitter();
    child.stdout = new EventEmitter();
    child.stderr = new EventEmitter();
    queueMicrotask(() => child.emit('close', 0, null));
    return child;
  };

  let outText = '';
  const code = await runWorktreeSetup(['--link-from', base, '--no-copy-native', '--packages', '.,apps/relay'], {
    repoRoot: wt,
    spawn: fakeSpawn,
    writeOut: (s) => {
      outText += s;
    },
  });
  assert.equal(code, 0);
  assert.equal(spawned.length, 1);
  assert.deepEqual(spawned[0].args, ['ci', '--prefer-offline', '--no-audit', '--no-fund', '--prefix', 'apps/relay']);
  assert.equal(spawned[0].onnx, 'skip');
  assert.match(outText, /root: linked/);
  assert.match(outText, /apps\/relay: fallback to npm ci/);
});
