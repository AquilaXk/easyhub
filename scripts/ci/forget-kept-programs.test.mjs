import assert from 'node:assert/strict';
import { existsSync, mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, symlinkSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { basename, dirname, join } from 'node:path';
import test from 'node:test';
import { pathToFileURL } from 'node:url';

import {
  forgetPrograms,
  lockedPathPackages,
  pathPackagesOutside,
  profileFoldersOf,
  programsOf,
  targetOf,
} from './forget-kept-programs.mjs';

const HASH = '0123456789abcdef';
const PROGRAMS = [
  { name: 'easyhub', kind: 'bin' },
  { name: 'easyhubd', kind: 'bin' },
  { name: 'easyhub-askpass', kind: 'bin' },
  { name: 'replay-probe', kind: 'example' },
];

/** A checkout with a manifest and its target folder. */
function kept(t) {
  const root = realpathSync(mkdtempSync(join(tmpdir(), 'kept-target-')));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const target = join(root, 'target');
  const manifest = join(root, 'Cargo.toml');
  return { root, target, manifest, metadata: { target_directory: target, build_directory: target, workspace_root: root } };
}

const write = (target, files) => {
  for (const file of files) {
    mkdirSync(dirname(join(target, file)), { recursive: true });
    writeFileSync(join(target, file), file);
  }
};

const forget = (target, options = {}) => forgetPrograms({ target, folders: profileFoldersOf(target), programs: PROGRAMS, ...options });

// The Windows build folder of the project's machine as run 46204864593 found it: the programs of the 1.5.1 build of the day
// before, under the names cargo gives an MSVC executable whatever build made it, beside what every build names by its own hash.
// Among them those of a build whose target its configuration selected (CARGO_BUILD_TARGET, build.target: the triple's folder
// even for the host's own), which no step names.
test('a kept build folder keeps no program of an earlier build in any profile folder, and keeps everything a later build reuses', (t) => {
  const { target } = kept(t);
  const fingerprints = ['debug', 'release', 'x86_64-pc-windows-msvc/debug', 'x86_64-pc-windows-msvc/release'].map(
    (folder) => `${folder}/.fingerprint/easyhub-entry-${HASH}/bin-easyhub`
  );
  const programs = [
    'debug/deps/easyhub.exe',
    'debug/easyhub.exe',
    'debug/deps/easyhubd.exe',
    'debug/easyhubd.exe',
    'x86_64-pc-windows-msvc/debug/deps/easyhub.exe',
    'x86_64-pc-windows-msvc/debug/easyhub.exe',
    'x86_64-pc-windows-msvc/release/deps/easyhub_askpass.exe',
    'x86_64-pc-windows-msvc/release/easyhub-askpass.exe',
    'debug/examples/replay_probe.exe',
    // a Unix build's copy of its program
    'release/easyhubd',
  ];
  const reused = [
    '.build-stamp',
    ...fingerprints,
    `debug/deps/easyhub-${HASH}.exe`,
    `debug/deps/node_free-${HASH}.exe`,
    `debug/deps/libeasyhub_core-${HASH}.rlib`,
    `debug/deps/serde_derive-${HASH}.dll`,
    `debug/build/easyhub-cli-${HASH}/output`,
    `release/deps/easyhubd-${HASH}`,
    'debug/deps/easyhub.pdb',
    // no fingerprints: nothing a build writes or calls fresh (a test's copy of a program)
    'tmp/node-free-daemon-1/easyhubd.exe',
    'nextest/easyhub.exe',
  ];
  write(target, [...programs, ...reused]);

  assert.deepEqual(
    profileFoldersOf(target).map((folder) => folder.slice(target.length + 1).replaceAll('\\', '/')).sort(),
    ['debug', 'release', 'x86_64-pc-windows-msvc/debug', 'x86_64-pc-windows-msvc/release']
  );
  assert.equal(forget(target), programs.length);

  for (const file of programs) assert.equal(existsSync(join(target, file)), false, `${file} stays for the next build to take as its own`);
  for (const file of reused) assert.equal(existsSync(join(target, file)), true, `${file} was removed`);
  assert.equal(forget(target), 0, 'a folder already without them');
  assert.deepEqual(profileFoldersOf(join(target, 'none')), [], 'a folder no build has made yet');
});

test('a layout the removal does not know fails the step instead of leaving a program in place', (t) => {
  const { root, target, manifest, metadata } = kept(t);
  assert.equal(targetOf({ metadata, manifest }), target);
  assert.throws(() => targetOf({ metadata: { ...metadata, build_directory: join(root, 'build') }, manifest }), /has a build directory of its own/);
  assert.throws(() => targetOf({ metadata: { ...metadata, target_directory: join(root, 'elsewhere') }, manifest }), /not the target folder beside it/);
  // a machine's folder outside the checkout (CARGO_TARGET_DIR) is the target folder where cargo reports it, and only there
  const outside = join(root, 'kept');
  assert.equal(targetOf({ metadata: { ...metadata, target_directory: outside, build_directory: outside }, manifest, kept: outside }), outside);
  assert.throws(() => targetOf({ metadata, manifest, kept: outside }), /not CARGO_TARGET_DIR/);

  // a cdylib or dylib of a path package keeps one file name whatever build made it, on every platform: a member's, or the library
  // of a path package outside the workspace, which cargo builds in every crate type it declares
  const pkg = (name, kind) => ({ id: name, name, targets: [{ name, kind: [kind], crate_types: [kind] }] });
  for (const kind of ['cdylib', 'dylib', 'wasm-thing'])
    assert.throws(() => programsOf([pkg('p', kind)]), new RegExp(`p target p is ${kind}`));
  for (const kind of ['cdylib', 'dylib'])
    assert.throws(() => programsOf([], [pkg('vendored', kind)]), new RegExp(`vendored target vendored is ${kind}`));
  assert.deepEqual(
    programsOf(
      [
        {
          name: 'easyhub-entry',
          targets: [
            { name: 'easyhub_entry', kind: ['lib'], crate_types: ['lib'] },
            { name: 'easyhub', kind: ['bin'], crate_types: ['bin'] },
            { name: 'handoff', kind: ['test'], crate_types: ['bin'] },
            { name: 'build-script-build', kind: ['custom-build'], crate_types: ['bin'] },
            { name: 'probe', kind: ['example'], crate_types: ['bin'] },
          ],
        },
      ],
      // cargo builds no program of a dependency
      [pkg('spawn-tool', 'bin'), pkg('vendored', 'rlib')]
    ),
    [
      { name: 'easyhub', kind: 'bin' },
      { name: 'probe', kind: 'example' },
    ]
  );

  write(target, ['debug/.fingerprint/x', 'debug/deps/easyhub.exe/inner']);
  assert.throws(() => forget(target), /easyhub\.exe is not a file where cargo writes easyhub/);
  rmSync(join(target, 'debug', 'deps', 'easyhub.exe'), { recursive: true });
  mkdirSync(join(root, 'elsewhere'));
  symlinkSync(join(root, 'elsewhere'), join(target, 'debug', 'easyhubd.exe'), 'junction');
  assert.throws(() => forget(target), /easyhubd\.exe is a link where cargo writes easyhubd/);
  // a link to a profile folder, and one to the folder of a triple whose profile folder holds a program of an earlier build: refused
  // without a look behind it, so nothing there is removed through it
  for (const [linked, to] of [
    ['debug', 'debug'],
    [join('aarch64-apple-darwin', 'debug'), 'debug'],
    ['x86_64-pc-windows-msvc', '.'],
  ]) {
    const { root: other, target: through } = kept(t);
    write(other, ['outside/debug/.fingerprint/x', 'outside/debug/deps/easyhub.exe']);
    mkdirSync(dirname(join(through, linked)), { recursive: true });
    symlinkSync(join(other, 'outside', to), join(through, linked), 'junction');
    assert.throws(() => profileFoldersOf(through), (error) => error.message.startsWith(`${join(through, linked)} is a link:`), linked);
    assert.equal(existsSync(join(other, 'outside', 'debug', 'deps', 'easyhub.exe')), true, linked);
  }
});

// native/core's lock: its members, the packages of a registry, and path packages outside the workspace (a vendored [patch] and an
// excluded crate) that only the lock and their own manifests name, read without the network.
test("the libraries of the lock's path packages outside the workspace are read from their own manifests", (t) => {
  const { root, manifest, metadata } = kept(t);
  writeFileSync(
    join(root, 'Cargo.lock'),
    [
      '# This file is automatically @generated by Cargo.',
      'version = 4',
      '',
      '[[package]]',
      'name = "easyhub-entry"',
      'version = "1.5.0"',
      'dependencies = [',
      ' "regress",',
      ']',
      '',
      '[[package]]',
      'name = "regress"',
      'version = "0.10.5"',
      '',
      '[[package]]',
      'name = "serde"',
      'version = "1.0.228"',
      'source = "registry+https://github.com/rust-lang/crates.io-index"',
      'checksum = "00"',
      '',
      '[[package]]',
      'name = "easyhub-spawn"',
      'version = "0.1.12"',
      '',
    ].join('\r\n')
  );
  const members = [{ name: 'easyhub-entry', version: '1.5.0', targets: [] }];
  assert.deepEqual(lockedPathPackages(readFileSync(join(root, 'Cargo.lock'), 'utf8'), members), [
    { name: 'regress', version: '0.10.5' },
    { name: 'easyhub-spawn', version: '0.1.12' },
  ]);
  const ids = { 'regress@0.10.5': 'vendor/regress#0.10.5', 'easyhub-spawn@0.1.12': 'crates/easyhub-spawn#0.1.12' };
  const at = (relativeId) => `path+${pathToFileURL(join(root, relativeId.split('#')[0])).href}#${relativeId.split('#')[1]}`;
  const libraries = { regress: 'rlib', 'easyhub-spawn': 'rlib' };
  const cargo = (words) => {
    if (words[0] === 'pkgid') return `${at(ids[words.at(-1)])}\n`;
    assert.deepEqual(words.slice(0, 5), ['metadata', '--offline', '--no-deps', '--format-version', '1'], 'nothing over the network');
    const name = basename(dirname(words.at(-1)));
    return JSON.stringify({ packages: [{ id: at(ids[Object.keys(ids).find((key) => key.startsWith(`${name}@`))]), name, targets: [{ name, kind: [libraries[name]], crate_types: [libraries[name]] }] }] });
  };
  const outside = pathPackagesOutside({ ...metadata, packages: members }, manifest, cargo);
  assert.deepEqual(outside.map(({ name }) => name), ['regress', 'easyhub-spawn']);
  assert.deepEqual(programsOf(members, outside), []);
  libraries['easyhub-spawn'] = 'cdylib';
  assert.throws(() => programsOf(members, pathPackagesOutside({ ...metadata, packages: members }, manifest, cargo)), /easyhub-spawn target easyhub-spawn is cdylib/);
  ids['regress@0.10.5'] = 'registry+https://github.com/rust-lang/crates.io-index#regress@0.10.5';
  assert.throws(() => pathPackagesOutside({ ...metadata, packages: members }, manifest, (words) => (words[0] === 'pkgid' ? ids[words.at(-1)] : cargo(words))), /not a path package/);
});

test('a program the step cannot remove stops the build, naming the file and what runs it', (t) => {
  const { target } = kept(t);
  write(target, ['debug/.fingerprint/x', 'debug/deps/easyhub.exe']);
  const busy = () => {
    throw Object.assign(new Error('resource busy or locked'), { code: 'EBUSY' });
  };
  assert.throws(
    () => forget(target, { remove: busy, holders: () => ['4242 "D:\\a\\target\\debug\\deps\\easyhub.exe" exec'] }),
    (error) => error.message.includes(join(target, 'debug', 'deps', 'easyhub.exe')) && /EBUSY\): run by 4242 /.test(error.message)
  );
  assert.throws(() => forget(target, { remove: () => {} }), /easyhub\.exe stays after its removal/);
});
