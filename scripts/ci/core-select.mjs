#!/usr/bin/env node
// Prints, as `name=value` lines (GitHub's output file format): core, core_scope (all | packages | none), core_packages,
// core_archive_args, core_filter, core_features, core_pg, core_pg_matrix, core_pg_macos, core_pg_macos_profiles, core_entry,
// core_tests, core_build, easyhubd_linux, easyhubd_windows, easyhubd_matrix_linux, easyhubd_matrix_windows, test_matrix_linux,
// test_matrix_macos, core_systems, core_macos, core_windows, core_lint_macos, windows_build, build_matrix_linux,
// build_matrix_macos, core_real_matrix, lint_matrix, core_doctests, core_daemon, store_key_<program>.
//
// --all is the full gate (every crate, three systems); --push-tier is a main push (every crate built and tested on Linux,
// plus representative macOS and Windows compile/lint and Windows core-real smoke); without either is a pull request (the crates
// the change can affect, Linux). --shipped is a release commit whose base passed the full gate: core-real on the three systems
// and no crate. Also store_key_<program>: the content key of each program a job keeps in its store (STORES).
//
// Usage: node scripts/ci/core-select.mjs --changed <file with one path per line> [--all | --push-tier] [--easyhubd-dev true|false]
//          [--easyhubd-windows true|false] [--shipped] [--metadata <cargo metadata json>] [--root <repository root>]
import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { readdirSync, readFileSync } from 'node:fs';
import { join, posix, relative, resolve, sep } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

import { buildScriptReads, isCoreInput, reachesOf, REVIEWED } from './core-inputs.mjs';

// A leg takes about this many tests (about 4,370 s of summed test time over 15,902 tests is 0.27 s a test: a leg of this size is
// four to five minutes of a four-core runner) and a run has at most `maxLegs` legs per OS. A system whose tests run slower
// names a smaller share of its own (`testsPerLeg`).
export const TESTS_PER_LEG = 4000;

// The systems the product ships on, one build job and its test legs each (Linux and macOS), or one combined
// build-and-test job (Windows). `nextest` is the name get.nexte.st serves the prebuilt binary under. Linux arm64 and
// macOS x64 are built by easyhubd-build.yml and not tested natively: the code that depends on the architecture is seven
// files (cfg(target_arch)), none of it a behaviour the x64/arm64 pair of these three systems does not run.
// Linux takes 3,000 a leg and up to six: its legs end a push's run, each pays about a minute of setup, and four legs of 19,085
// tests ran partitions of 116-199 s (run 45068609184), so six bring the slowest near two minutes of tests beside that minute.
// macOS takes 4,000 a leg and up to three: a hosted macos-15 runner is scarce (see below), so every extra leg is another
// acquisition and another 1.6 GB archive download; three legs of the 22,425-test full gate take about 7,475 tests each and
// bring the test tail below the archive build.
export const SYSTEMS = [
  // The Linux archive is built in the project's own PC's Ubuntu 22.04 (WSL: the hosted runner's release, so its glibc, and its
  // checkout path /home/runner/work/easyhub/easyhub). This is the archive of every push and pull request of the repository.
  {
    os: 'linux',
    runner: 'ubuntu-22.04',
    buildRunner: 'easyhub-pc-linux',
    testRunner: 'easyhub-pc-linux',
    daemonRunner: 'easyhub-pc-linux',
    nextest: 'linux',
    exe: '',
    maxLegs: 6,
    testsPerLeg: 3000,
  },
  // macOS builds its archive once (release-gate.yml core-build-macos) and runs three parallel test legs from it
  // (core-tests-macos), plus core-pg-macos for the listing, Postgres profiles and hand-off. The build, the Postgres job
  // and the single test leg of the project's own M4 run on `easyhub-m4-build` while it is on, or on hosted `macos-15`
  // otherwise; hosted `macos-15` runners face global ARM64 capacity constraints with a ~15-minute unacquired cancellation
  // timeout, so the legs are capped at three rather than Linux's six.
  {
    os: 'macos',
    runner: 'macos-15',
    buildRunner: 'easyhub-m4-build',
    testRunner: 'easyhub-m4-build',
    nextest: 'mac',
    exe: '',
    maxLegs: 3,
  },
  // Windows builds and tests in one job (release-gate.yml core-tests-windows), which has no legs here (no `maxLegs`): on the
  // project's own PC (`easyhub-pc`; `easyhub-pc2` stays free for easyhubd-build), with the PC off on the hosted runner. The
  // hosted runner's four cores took 47 minutes for the build (run 46606774374); an archive handed from a build job to test
  // jobs cost the PC 12 minutes to pack and 10 to upload (run 46677447914), or 20.8 to download one built elsewhere (run
  // 46517243897).
  {
    os: 'windows',
    runner: 'windows-2022',
    buildRunner: 'easyhub-pc',
    nextest: 'windows-tar',
    exe: '.exe',
  },
];

const HACK = 'easyhub-workspace-hack';
// The nextest profiles of the #[ignore]d tests that need a Postgres runtime (native/core/.config/nextest.toml), each with the one
// crate whose tests it selects.
export const PG_PROFILES = [
  { name: 'services-pg', package: 'easyhub-services' },
  { name: 'pg', package: 'easyhub-app-server-daemon' },
];
const slash = (path) => path.split(sep).join('/');

// A change to any of these reaches every crate: the build's own inputs, and this gate.
const WHOLE = [
  /^native\/core\/(Cargo\.(toml|lock)|clippy\.toml)$/,
  /^native\/rustfmt\.toml$/,
  /^native\/core\/(\.cargo|\.config|build-support)\//,
  /^rust-toolchain\.toml$/,
  /^\.github\/workflows\/release-gate\.yml$/,
  /^\.github\/actions\/install-nextest\/action\.yml$/,
  /^scripts\/ci\//,
];

// What every program's build reads beyond the crates it compiles: the workspace manifest and lockfile, the cargo config, the
// patched vendor crates and the toolchain pin.
const WORKSPACE_INPUTS = /^(native\/core\/(Cargo\.(toml|lock)|\.cargo\/|vendor\/)|rust-toolchain\.toml$)/;

// Node and Python test files, outside the crates, are loaded by no Rust job (a crate's own files are classified by their crate).
const NODE_TEST = /(?:\.test|-test)\.(?:mjs|ts)$|^benchmarks\/.*(?:\/tests\/|\/test_[^/]*\.py$)/;

// The libraries of four standalone native tools are built into the core by the crates of the same name (their sources are
// `path = "../../../easyhub-spawn/src/lib.rs"` and so on); their own tests are not compiled by the core.
const STANDALONE =
  /^native\/(easyhub-(?:spawn|patch|graph|secure-desktop))\/(?:src\/|Cargo\.(?:toml|lock)$|build\.rs$)/;

// Reader text classification only: a changed file propagates whatever its name; a reader in these files reaches its tests alone.
const TEST_ONLY = /(^|\/)(tests|benches|examples)\/|_tests?\.rs$|\/tests\.rs$/;
// The folders of a crate (relative to it) that only its test, bench and example targets compile.
const TARGET_ONLY = /^(tests|benches|examples)\//;

const escapeRegExp = (text) => text.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');

function walkRust(dir, out = []) {
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    if (entry.name === 'target' || entry.name === 'node_modules') continue;
    const path = join(dir, entry.name);
    if (entry.isDirectory()) walkRust(path, out);
    else if (entry.name.endsWith('.rs')) out.push(path);
  }
  return out;
}

export function readWorkspace({ root, metadata }) {
  const meta =
    metadata ??
    JSON.parse(
      execFileSync(
        'cargo',
        [
          'metadata',
          '--locked',
          '--no-deps',
          '--format-version',
          '1',
          '--manifest-path',
          join(root, 'native/core/Cargo.toml'),
        ],
        { cwd: join(root, 'native/core'), encoding: 'utf8', maxBuffer: 1 << 28 }
      )
    );
  const names = new Set(meta.packages.map((pkg) => pkg.name));
  return meta.packages.map((pkg) => ({
    name: pkg.name,
    dir: slash(relative(root, resolve(pkg.manifest_path, '..'))),
    deps: [...new Set(pkg.dependencies.map((dep) => dep.name).filter((name) => names.has(name)))],
    // What a build of the crate compiles: normal and build dependencies, optional ones included.
    buildDeps: [
      ...new Set(
        pkg.dependencies
          .filter((dep) => dep.kind !== 'dev')
          .map((dep) => dep.name)
          .filter((name) => names.has(name))
      ),
    ],
    requiredFeatures: [...new Set((pkg.targets ?? []).flatMap((target) => target['required-features'] ?? []))],
  }));
}

// One read of each crate's sources, split into what its tests alone compile and the rest.
function crateTexts(root) {
  const texts = new Map();
  return (crate) => {
    if (!texts.has(crate.name)) {
      const product = [];
      const tests = [];
      let count = 0;
      for (const file of walkRust(join(root, crate.dir))) {
        const text = readFileSync(file, 'utf8');
        const inside = slash(relative(join(root, crate.dir), file));
        // A path named in a comment is prose, not a read.
        (TEST_ONLY.test(inside) ? tests : product).push(text.replace(/^[ \t]*\/\/.*$/gm, ''));
        count += (text.match(/#\[\s*(?:[A-Za-z0-9_]+::)*(?:test|rstest|test_case)\b/g) ?? []).length;
      }
      texts.set(crate.name, { product: product.join('\n'), tests: tests.join('\n'), count });
    }
    return texts.get(crate.name);
  };
}

// A crate names a path when its sources spell a prefix of it two or more segments deep (`fixtures/agent`) or join its first
// two segments one after the other (`.join("fixtures").join("agent")`), or spell a crate's folder as a path segment.
function pathNames(path) {
  const parts = path.split('/');
  const forms = [parts];
  if (path.startsWith('native/core/')) forms.push(parts.slice(2));
  if (path.startsWith('native/core/crates/')) forms.push(parts.slice(3));
  const plain = new Set();
  const joined = [];
  for (const form of forms) {
    const minimum = form[0] === 'native' && form[1] === 'core' ? 4 : 2;
    for (let end = form.length; end >= minimum; end -= 1) plain.add(form.slice(0, end).join('/'));
    // A crate's own name counts only as a path segment (`easyhub-store/src`, `.join("easyhub-store")`): prose names crates freely.
    // nosemgrep: javascript.lang.security.audit.detect-non-literal-regexp.detect-non-literal-regexp escaped with escapeRegExp
    if (form.length === 1) joined.push(new RegExp(`${escapeRegExp(form[0])}["'/\\\\]`));
    if (form.length >= 2 && minimum === 2)
      // nosemgrep: javascript.lang.security.audit.detect-non-literal-regexp.detect-non-literal-regexp escaped with escapeRegExp
      joined.push(new RegExp(`"${escapeRegExp(form[0])}"[\\s\\S]{0,160}?"${escapeRegExp(form[1])}"`));
  }
  return { plain: [...plain], joined };
}

function crateReaders(root, crates) {
  const textOf = crateTexts(root);
  const readerCache = new Map();
  const readers = (path) => {
    if (readerCache.has(path)) return readerCache.get(path);
    const { plain, joined } = pathNames(path);
    const hit = (text) => plain.some((key) => text.includes(key)) || joined.some((re) => re.test(text));
    const product = [];
    const testOnly = [];
    for (const crate of crates) {
      if (crate.name === HACK) continue;
      const text = textOf(crate);
      if (hit(text.product)) product.push(crate.name);
      else if (hit(text.tests)) testOnly.push(crate.name);
    }
    const result = { product, testOnly };
    readerCache.set(path, result);
    return result;
  };
  return { textOf, readers };
}
function classifyChanges({ changed, all, owner, readers }) {
  let whole = all;
  const direct = new Set();
  const propagate = new Set();
  const reasons = [];
  for (const raw of changed) {
    const path = slash(raw.trim());
    if (!path) continue;
    if (whole) break;
    // Only the standalone jobs load this file; workspace jobs use native/core/.config/nextest.toml.
    if (path === 'native/.config/nextest-standalone.toml') continue;
    if (NODE_TEST.test(path) && !owner(path)) continue;
    if (WHOLE.some((re) => re.test(path))) {
      whole = true;
      reasons.push(`${path}: reaches every crate`);
      continue;
    }
    const standalone = STANDALONE.exec(path);
    if (standalone) {
      direct.add(standalone[1]);
      propagate.add(standalone[1]);
      continue;
    }
    const crate = owner(path);
    if (crate) {
      if (crate.name === HACK) {
        whole = true;
        reasons.push(`${path}: the workspace hack changes every crate's features`);
        continue;
      }
      direct.add(crate.name);
      // A tests/ filename is not ownership proof: other crates use #[path]
      // to compile those very modules (app-server-daemon reads app-server tests).
      // Propagate all owned changes; a reader propagates when its product sources read the path.
      propagate.add(crate.name);
      // Readers of the file by its path, and of the crate's folder by name (a test that walks the crate's sources).
      for (const found of [readers(path), readers(crate.dir)]) {
        for (const name of found.product) {
          direct.add(name);
          propagate.add(name);
        }
        for (const name of found.testOnly) direct.add(name);
      }
      continue;
    }
    // Outside the crates: a declared core input reaches every crate, since its readers are not provably complete; any other path
    // is read by no core job (scripts/ci/core-inputs.mjs: the wiring test fails on a core source that reads outside that set).
    // The sources' mention of a path is no reader proof here: README.md, apps/desktop and the mobile workflows are named in
    // comments and messages of crates that never read them.
    if (isCoreInput(path)) {
      whole = true;
      reasons.push(`${path}: a core input outside the crates; reader inventory is not provably complete`);
    }
  }
  return { whole, direct, propagate, reasons };
}

function affectedPackages({ crates, byName, direct, propagate }) {
  // What compiles a changed or reading crate into its own build: reverse normal and build dependencies. A dev dependency
  // reaches only that crate's tests, so it is added once at the end and carries no further. Source readers are settled
  // by classifyChanges: a crate reached through a dependency has no changed file for another crate to read.
  const reached = new Set(propagate);
  for (let grew = true; grew; ) {
    grew = false;
    for (const crate of crates) {
      if (!reached.has(crate.name) && crate.buildDeps.some((dep) => reached.has(dep))) {
        reached.add(crate.name);
        grew = true;
      }
    }
  }
  const tested = crates.filter((crate) => crate.deps.some((dep) => reached.has(dep))).map((crate) => crate.name);
  const affected = new Set([...direct, ...reached, ...tested]);
  // Core media replays spawn this binary beside deps; include its package so
  // nextest archives the non-test executable and its CARGO_BIN_EXE metadata.
  if (affected.size && byName.has('easyhub-exthost-worker')) affected.add('easyhub-exthost-worker');
  affected.delete(HACK);
  return [...affected].filter((name) => byName.has(name)).sort();
}

// The #[ignore]d tests that need a Postgres runtime run from the core test build; a profile whose package is not in the build
// has nothing to run, and `--no-tests=fail` would fail it. Linux always, one leg per profile; macOS in the full gate (`all`),
// both profiles inside `core-pg-macos` from the archive `core-build-macos` made.
function pgProfilesOf(selected) {
  return PG_PROFILES.filter((profile) => selected.some((crate) => crate.name === profile.package)).map(
    (profile) => profile.name
  );
}

// The manifest folders of the packages whose rustdoc blocks a doctest leg runs (coverage/plan.json `rust.doctests`).
const DOCTEST_DIRS = JSON.parse(
  readFileSync(new URL('./coverage/plan.json', import.meta.url), 'utf8')
).rust.doctests.map((entry) => entry.manifestDir);

// Where the macOS jobs run while the project's own Mac is on (otherwise hosted `macos-15`): `macos_gate` runs the jobs
// that read or build the archive (`core-build-macos`, `core-pg-macos`, and the single M4 leg of `core-tests-macos`), and
// `macos_side` runs Wave-1 `runtime-macos` and Wave-2 `core-lint-macos`. Signing and packaging run on hosted runners only
// (release.yml, server-cores-build.yml, mobile-ios.yml).
const OWN_MACS = { macos_gate: 'easyhub-m4-build', macos_side: 'easyhub-m4-build2' };

// core-real's systems, with the target of the shipped easyhubd the release's call boots (release.yml `easyhubd`).
const REAL = {
  linux: { runner: 'ubuntu-22.04', unix: true, target: 'x86_64-unknown-linux-gnu' },
  // Always hosted: release macOS lanes (release.yml, server-cores-build.yml, mobile-ios.yml) run on GitHub-hosted runners.
  macos: { runner: 'macos-15', unix: true, target: 'aarch64-apple-darwin' },
  windows: { runner: 'windows-2022', unix: false, target: 'x86_64-pc-windows-msvc' },
};
function jobMatrices({ scope, tests, entry, easyhubdDev, easyhubdWindows, systems, ownMachines }) {
  // The dev daemon is its own job per system (`easyhubd-linux`, `easyhubd-windows`), beside the archive build rather than after it. The Linux entry scenarios
  // (core-entry) drive it even when no Node lane needs it. The Windows hidden-window app boot (desktop-computer) starts the
  // app against this run's Windows dev daemon.
  const wantsDaemon = (system) =>
    ((easyhubdDev || entry) && system.os === 'linux') || (easyhubdWindows && system.os === 'windows');
  const easyhubd = SYSTEMS.filter(wantsDaemon).map(
    ({ maxLegs, testsPerLeg, buildRunner, testRunner, daemonRunner, ...system }) => system
  );
  // One test job per system, each needing only its own system's archive.
  const test = {};
  const build = {};
  for (const { maxLegs, testsPerLeg = TESTS_PER_LEG, buildRunner, testRunner, daemonRunner, ...system } of SYSTEMS) {
    const on = scope !== 'none' && systems.includes(system.os);
    const buildOwn = Boolean(buildRunner) && ownMachines.includes(buildRunner);
    // One build of the selection per system, on one runner.
    const runner = buildOwn ? buildRunner : system.runner;
    build[system.os] = on ? [{ os: system.os, runner }] : [];
    // An own test runner runs every test of its system in one leg: it is one runner, so more legs would only queue.
    const testOwn = Boolean(testRunner) && ownMachines.includes(testRunner);
    let legs = 0;
    if (on && maxLegs) legs = testOwn ? 1 : Math.min(maxLegs, Math.max(1, Math.ceil(tests / testsPerLeg)));
    test[system.os] = Array.from({ length: legs }, (_, index) => ({
      ...system,
      runner: testOwn ? testRunner : system.runner,
      part: index + 1,
      of: legs,
    }));
  }
  // When core-build-<os> already takes the project's own machine, keep easyhubd-<os> on the hosted runner so the two jobs run
  // in parallel instead of queueing behind each other on the one machine. A system that names no `daemonRunner` (Windows)
  // builds its daemon on the hosted runner always.
  const daemonMatrixFor = (os, wanted) => {
    if (!wanted) return [];
    const system = SYSTEMS.find((entry) => entry.os === os);
    const archiveOnOwn = build[os].some((entry) => entry.runner === system.daemonRunner);
    return [
      {
        os: system.os,
        runner:
          !archiveOnOwn && system.daemonRunner && ownMachines.includes(system.daemonRunner)
            ? system.daemonRunner
            : system.runner,
        exe: system.exe,
      },
    ];
  };
  const easyhubdLinuxMatrix = daemonMatrixFor('linux', easyhubdDev || entry);
  const easyhubdWindowsMatrix = daemonMatrixFor('windows', easyhubdWindows);
  return { easyhubd, easyhubdLinuxMatrix, easyhubdWindowsMatrix, test, build };
}

// The crate that owns a path: the one with the deepest directory containing it.
const ownerOf = (crates) => (path) =>
  crates
    .filter((crate) => path === crate.dir || path.startsWith(`${crate.dir}/`))
    .sort((a, b) => b.dir.length - a.dir.length)[0];

// The programs a job keeps in a store keyed by their inputs instead of building them again (release-gate.yml): the development
// easyhubd with the two programs built beside it (jobs easyhubd-<os>), the release easyhubd (core-real), the relay (relay-rust).
export const STORES = {
  easyhubd_dev: ['easyhub-cli', 'easyhub-entry', 'easyhub-askpass'],
  easyhubd: ['easyhub-cli'],
  relay: ['easyhub-relay'],
};

/**
 * The inputs of a program built from `packages`, as indexes into `stage`: every tracked file of the crates its build compiles, the
 * workspace manifest, lockfile, cargo config, vendor crates and toolchain pin (WORKSPACE_INPUTS), and the paths outside the crates
 * that its compiled sources and build scripts read (the folder of a module file read through #[path]). Not this gate, its scripts,
 * nor the rest of the core inputs. A crate is compiled when it is a normal or build dependency of one
 * compiled (optional ones included, whatever the features), or when a source the build compiles (any but a crate's tests/,
 * benches/ and examples/, and every file a compiled one includes) reaches into it (core-inputs.mjs reachesOf:
 * include_str!, include_bytes!, include!, #[path], the fixture macros, the CARGO_MANIFEST_DIR climbs; a reach to the repository
 * root counts what REVIEWED says it reads, and a reach the scan cannot resolve counts every crate).
 * @param {string[]} stage `git ls-files -s` entries: `<mode> <object> <stage>\t<path>`
 */
export function storeInputs({ root, crates, stage, packages }) {
  const byName = new Map(crates.map((crate) => [crate.name, crate]));
  const owner = ownerOf(crates);
  const paths = stage.map((entry) => entry.slice(entry.indexOf('\t') + 1));
  const tracked = new Set(paths);
  // A program's build compiles no file of a crate's tests/, benches/ or examples/ unless a compiled source includes it.
  const sources = new Map();
  for (const path of paths) {
    const crate = path.endsWith('.rs') && !path.includes('/vendor/') && owner(path);
    if (crate && !TARGET_ONLY.test(path.slice(crate.dir.length + 1)))
      sources.set(crate.name, [...(sources.get(crate.name) ?? []), path]);
  }
  const built = new Set();
  const reads = new Set();
  const scanned = new Set();
  const pending = [...packages];
  const files = [];
  const add = (name) => {
    if (name && !built.has(name)) pending.push(name);
  };
  // A manifest's `path = "../..."` (a [lib] path, a path dependency) reaches beyond its crate.
  const manifests = new Set();
  const scanManifest = (dir) => {
    if (manifests.has(dir) || !tracked.has(`${dir}/Cargo.toml`)) return;
    manifests.add(dir);
    const manifest = readFileSync(join(root, dir, 'Cargo.toml'), 'utf8');
    for (const match of manifest.matchAll(/\bpath\s*=\s*"([^"]+)"/g)) read(posix.normalize(posix.join(dir, match[1])));
    // `name.workspace = true` takes the path the workspace manifest gives the dependency.
    for (const match of manifest.matchAll(
      /^([\w-]+)(?:\.workspace\s*=\s*true|\s*=\s*\{[^}\n]*\bworkspace\s*=\s*true)/gm
    ))
      if (workspacePaths.has(match[1])) read(posix.normalize(posix.join('native/core', workspacePaths.get(match[1]))));
  };
  const workspacePaths = new Map();
  if (tracked.has('native/core/Cargo.toml'))
    for (const match of readFileSync(join(root, 'native/core/Cargo.toml'), 'utf8').matchAll(
      /^([\w-]+)\s*=\s*\{[^}\n]*\bpath\s*=\s*"([^"]+)"/gm
    ))
      workspacePaths.set(match[1], match[2]);
  // A crate outside the workspace (the core's build of native/easyhub-spawn and the three like it, which `cargo metadata` of the
  // workspace does not list) and a standalone native tool are read whole: manifest, build script and every source, each scanned.
  const readTree = (dir) => {
    if (reads.has(dir)) return;
    reads.add(dir);
    for (const file of paths) if (file.startsWith(`${dir}/`) && file.endsWith('.rs')) files.push(file);
    scanManifest(dir);
  };
  function read(path) {
    const crate = owner(path);
    add(crate?.name);
    if (crate) return;
    const tree = /^native\/(?:easyhub-[^/]+|core\/crates\/[^/]+)/.exec(path)?.[0];
    // otherwise a module file brings its siblings: the folder of a Rust source is read
    if (tree) readTree(tree);
    else reads.add(path.endsWith('.rs') ? posix.dirname(path) : path);
  }
  while (pending.length || files.length) {
    if (pending.length) {
      const name = pending.pop();
      if (built.has(name)) continue;
      built.add(name);
      const crate = byName.get(name);
      if (!crate) continue;
      for (const dep of crate.buildDeps) add(dep);
      files.push(...(sources.get(name) ?? []));
      scanManifest(crate.dir);
      continue;
    }
    const file = files.pop();
    if (scanned.has(file)) continue;
    scanned.add(file);
    const base = owner(file)?.dir ?? file.slice(0, file.lastIndexOf('/'));
    const text = readFileSync(join(root, file), 'utf8');
    for (const reach of reachesOf(file, text, base)) {
      if (reach.path !== undefined) {
        read(reach.path);
        if (reach.path.endsWith('.rs') && tracked.has(reach.path)) files.push(reach.path);
      } else if (reach.review === 'root') for (const path of REVIEWED[file]?.reads ?? []) read(path);
      else for (const other of crates) add(other.name);
    }
    if (file.endsWith('/build.rs')) for (const path of buildScriptReads(text, base)) read(path);
  }
  // A path a compiled source reads that no crate owns: itself and what is under it, else (a file no one tracks, such as a
  // generated one a build script watches through its folder) the nearest folder that holds a tracked file.
  const roots = [...reads].map((read) => {
    let root = read;
    while (root && root !== '.' && !paths.some((path) => path === root || path.startsWith(`${root}/`)))
      root = posix.dirname(root);
    return root;
  });
  const inputs = [];
  paths.forEach((path, index) => {
    const crate = owner(path);
    if (
      crate
        ? built.has(crate.name)
        : WORKSPACE_INPUTS.test(path) || roots.some((root) => path === root || path.startsWith(`${root}/`))
    )
      inputs.push(index);
  });
  return { built, inputs };
}

function storeKey(options) {
  const { inputs } = storeInputs(options);
  const hash = createHash('sha256').update(`${options.packages.join(',')}\n`);
  for (const index of inputs) hash.update(`${options.stage[index]}\n`);
  return hash.digest('hex').slice(0, 40);
}

/**
 * @param {object} options
 * @param {boolean} [options.all] the full gate: every crate on the three systems, whatever changed
 * @param {boolean} [options.pushTier] main-push tier: every crate on Linux plus representative macOS/Windows compile/lint and
 *   Windows core-real smoke, without the heavy macOS archive/tests or monolithic Windows workspace test job
 * @param {boolean} [options.shipped] a release commit whose base passed the full gate: no crate is selected, and core-real
 *   runs on the three systems, on the release's own build
 * @param {string[]} [options.stage] the tracked files (`git ls-files -s`), for the store keys
 * @param {string[]} [options.ownMachines] the project's own runners that are online now (SYSTEMS `buildRunner`): a system
 *   whose machine is among them builds its archive (and its dev daemon when core-build-<os> is not using that machine)
 *   there, any other on its hosted runner. None for a pull request from a fork.
 */
export function selectCore({
  root,
  changed,
  all = false,
  pushTier = false,
  shipped = false,
  ownMachines = [],
  easyhubdDev = false,
  easyhubdWindows = false,
  metadata,
  stage,
}) {
  const crates = readWorkspace({ root, metadata });
  const byName = new Map(crates.map((crate) => [crate.name, crate]));
  const owner = ownerOf(crates);

  const { textOf, readers } = crateReaders(root, crates);
  const { whole, direct, propagate, reasons } = classifyChanges({ changed, all: all || pushTier, owner, readers });

  let scope = 'none';
  let packages = [];
  if (whole) {
    scope = 'all';
    packages = crates.map((crate) => crate.name).sort();
  } else {
    packages = affectedPackages({ crates, byName, direct, propagate });
    if (packages.length) scope = 'packages';
  }

  const selected =
    scope === 'all' ? crates.filter((crate) => crate.name !== HACK) : packages.map((name) => byName.get(name));
  const tests = selected.reduce((sum, crate) => sum + textOf(crate).count, 0);

  const archiveArgs = scope === 'all' ? '--workspace' : packages.map((name) => `-p ${name}`).join(' ');
  const filter = scope === 'all' ? 'all()' : packages.map((name) => `package(=${name})`).join(' | ');
  // Some relay test targets are built only with its test-support feature (their required-features); the feature
  // is named with its package, which cargo accepts only for a package the build selects.
  const features = selected
    .flatMap((crate) => crate.requiredFeatures.map((feature) => `${crate.name}/${feature}`))
    .join(',');
  const pgProfiles = pgProfilesOf(selected);
  const [linuxSystem] = SYSTEMS.filter((system) => system.os === 'linux').map(
    ({ maxLegs, buildRunner, testRunner, daemonRunner, ...system }) => system
  );
  const pgMatrix = pgProfiles.map((profile) => ({ ...linuxSystem, profile }));
  // The full gate builds and tests on the three systems; push-tier and pull requests build and test on Linux.
  const systems = all ? SYSTEMS.map((system) => system.os) : ['linux'];
  const pgMacos = all ? pgProfiles : [];
  const entry = selected.some((crate) => crate.name === 'easyhub-entry');
  const { easyhubd, easyhubdLinuxMatrix, easyhubdWindowsMatrix, test, build } = jobMatrices({
    scope,
    tests,
    entry,
    easyhubdDev,
    easyhubdWindows,
    systems,
    ownMachines,
  });
  // Full gate and shipped runs smoke core-real on all three systems; push-tier adds Windows core-real (fast Job Object
  // helper + harness smoke, no shipping easyhubd build) while keeping macOS paced to runtime-macos + core-lint-macos.
  const realSystems = shipped || all ? SYSTEMS.map((system) => system.os) : pushTier ? ['linux', 'windows'] : ['linux'];
  const real = realSystems.map((os) => ({ os, ...REAL[os] }));
  // Clippy and the plain stable compile on Linux and Windows in Wave 1 (both full gate and push-tier); macOS runs in its
  // own paced job (`core-lint-macos`, after `runtime-macos`, on `macos_side`) so Wave 1 never queues more than two hosted
  // macos-15 jobs (one on push-tier).
  const lintSystems = all || pushTier ? ['linux', 'windows'] : ['linux'];
  const lint =
    scope === 'none'
      ? []
      : SYSTEMS.filter((system) => system.os !== 'macos' && lintSystems.includes(system.os)).map(({ os, runner }) => ({
          os,
          runner,
        }));
  const coreLintMacos = scope !== 'none' && (all || pushTier);
  // The doctest packages (coverage/plan.json rust.doctests) the selection holds.
  const doctests = selected.filter((crate) => DOCTEST_DIRS.includes(crate.dir)).map((crate) => crate.name);
  return {
    core: scope !== 'none',
    core_systems: JSON.stringify(scope === 'none' ? [] : systems),
    core_macos: scope !== 'none' && systems.includes('macos'),
    core_windows: scope !== 'none' && systems.includes('windows'),
    core_lint_macos: coreLintMacos,
    build_matrix_linux: JSON.stringify({ include: build.linux }),
    build_matrix_macos: JSON.stringify({ include: build.macos }),
    core_real_matrix: JSON.stringify({ include: real }),
    lint_matrix: JSON.stringify({ include: lint }),
    core_doctests: JSON.stringify(doctests),
    // Clippy lints the daemon, so it runs when the selection holds it.
    core_daemon: selected.some((crate) => crate.name === 'easyhub-app-server-daemon'),
    core_scope: scope,
    core_packages: scope === 'all' ? '' : packages.join(' '),
    core_archive_args: archiveArgs,
    core_filter: filter,
    core_features: features,
    core_pg: pgMatrix.length > 0,
    core_pg_matrix: JSON.stringify({ include: pgMatrix }),
    core_pg_macos: pgMacos.length > 0,
    core_pg_macos_profiles: JSON.stringify(pgMacos),
    core_entry: entry,
    core_tests: tests,
    core_build: scope !== 'none',
    easyhubd_linux: easyhubd.some((system) => system.os === 'linux'),
    easyhubd_windows: easyhubd.some((system) => system.os === 'windows'),
    easyhubd_matrix_linux: JSON.stringify({ include: easyhubdLinuxMatrix }),
    easyhubd_matrix_windows: JSON.stringify({ include: easyhubdWindowsMatrix }),
    test_matrix_linux: JSON.stringify({ include: test.linux }),
    test_matrix_macos: JSON.stringify({ include: test.macos }),
    ...Object.fromEntries(
      Object.entries(OWN_MACS).map(([output, runner]) => [output, ownMachines.includes(runner) ? runner : 'macos-15'])
    ),
    // Where Windows builds and tests (core-tests-windows): the PC while it is on.
    windows_build: build.windows[0]?.runner ?? SYSTEMS.find((system) => system.os === 'windows').runner,
    ...(stage
      ? {
          store_key_easyhubd_dev: storeKey({ root, crates, stage, packages: STORES.easyhubd_dev }),
          store_key_easyhubd: storeKey({ root, crates, stage, packages: STORES.easyhubd }),
          store_key_relay: storeKey({ root, crates, stage, packages: STORES.relay }),
        }
      : {}),
    reasons,
  };
}

function parseArgs(argv) {
  const out = { all: false, pushTier: false, easyhubdDev: false };
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === '--all') out.all = true;
    else if (arg === '--push-tier') out.pushTier = true;
    else if (arg === '--shipped') out.shipped = true;
    else if (arg === '--own-machines') out.ownMachines = argv[++i].split(',').filter(Boolean);
    else if (arg === '--changed') out.changed = argv[++i];
    else if (arg === '--easyhubd-dev') out.easyhubdDev = argv[++i] === 'true';
    else if (arg === '--easyhubd-windows') out.easyhubdWindows = argv[++i] === 'true';
    else if (arg === '--metadata') out.metadata = argv[++i];
    else if (arg === '--root') out.root = argv[++i];
    else throw new Error(`unknown argument ${arg}`);
  }
  return out;
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const args = parseArgs(process.argv.slice(2));
  const root = resolve(args.root ?? fileURLToPath(new URL('../..', import.meta.url)));
  const changed = args.changed ? readFileSync(args.changed, 'utf8').split(/\r?\n/).filter(Boolean) : [];
  const result = selectCore({
    root,
    changed,
    all: args.all,
    pushTier: args.pushTier,
    shipped: args.shipped,
    ownMachines: args.ownMachines,
    easyhubdDev: args.easyhubdDev,
    easyhubdWindows: args.easyhubdWindows,
    metadata: args.metadata ? JSON.parse(readFileSync(args.metadata, 'utf8')) : undefined,
    stage: execFileSync('git', ['ls-files', '-s', '-z'], { cwd: root, encoding: 'utf8', maxBuffer: 1 << 28 })
      .split('\0')
      .filter(Boolean),
  });
  const { reasons, ...outputs } = result;
  for (const reason of reasons) console.error(`[core-select] ${reason}`);
  console.error(
    `[core-select] scope ${result.core_scope}: ${result.core_packages || '(every crate)'}; ${result.core_tests} tests, legs ${SYSTEMS.filter(
      (system) => system.maxLegs
    )
      .map((system) => `${system.os} ${JSON.parse(result[`test_matrix_${system.os}`]).include.length}`)
      .join(', ')}`
  );
  for (const [name, value] of Object.entries(outputs)) console.log(`${name}=${value}`);
}
