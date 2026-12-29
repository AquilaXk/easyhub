// Runs scripts/gate-local.mjs from a stubbed checkout (every build and check
// command is a no-op; the test runner stand-in lists one file per lane and
// runs nothing), with its temp root pointed at a private directory.
import assert from 'node:assert/strict';
import { spawn, spawnSync } from 'node:child_process';
import { copyFile, mkdir, mkdtemp, readdir, readFile, rm, utimes, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import test from 'node:test';
import { fileURLToPath } from 'node:url';

const here = fileURLToPath(new URL('.', import.meta.url));
const DAY_MS = 24 * 60 * 60 * 1000;

async function stubbedCheckout(t) {
  const root = await mkdtemp(join(tmpdir(), 'easyhub-gate-local-test-'));
  t.after(() => rm(root, { recursive: true, force: true }));
  await mkdir(join(root, 'scripts', 'lib'), { recursive: true });
  await mkdir(join(root, 'apps', 'desktop'), { recursive: true });
  await copyFile(join(here, 'gate-local.mjs'), join(root, 'scripts', 'gate-local.mjs'));
  for (const name of [
    'gate-scheduler.mjs',
    'gate-timing-reporter.mjs',
    'jsdom-cache.mjs',
    'run-node-tests.mjs',
    'stale-temp.mjs',
    'test-failure-records.mjs',
    'test-failure-summary.mjs',
  ])
    await copyFile(join(here, 'lib', name), join(root, 'scripts', 'lib', name));
  await writeFile(join(root, 'scripts', 'check-changelog-locales.mjs'), '');
  // Stand-in for scripts/test.mjs: `--list` prints one file of the selected
  // lane in the real runner's `<lane> <file>` form, so every lane gets a
  // shard; running a shard passes without running anything.
  await writeFile(
    join(root, 'scripts', 'test.mjs'),
    [
      "const slow = process.argv.includes('slow');",
      "if (process.argv.includes('--list')) console.log(slow ? 'slow  stub.slow.test.mjs' : 'fast  stub.test.mjs');",
    ].join('\n')
  );
  const noop = 'node -e 0';
  await writeFile(
    join(root, 'package.json'),
    JSON.stringify({
      scripts: {
        'typecheck:packages': noop,
        test: 'node scripts/test.mjs',
        'test:slow': 'node scripts/test.mjs --lane slow',
      },
    })
  );
  await writeFile(
    join(root, 'apps', 'desktop', 'package.json'),
    JSON.stringify({
      scripts: {
        build: noop,
        test: 'node ../../scripts/test.mjs',
        'test:slow': 'node ../../scripts/test.mjs --lane slow',
      },
    })
  );
  return root;
}

function runGate(root, tempRoot, extraArgs = []) {
  // The stub checkout is no git work tree, and no enclosing one may stand in
  // for it: the gate then keeps no timing history anywhere.
  const env = {
    ...process.env,
    TEMP: tempRoot,
    TMP: tempRoot,
    TMPDIR: tempRoot,
    GIT_CEILING_DIRECTORIES: dirname(root),
  };
  delete env.EASYHUB_TEST_CONCURRENCY;
  delete env.NODE_TEST_CONTEXT;
  return new Promise((resolve, reject) => {
    const child = spawn(process.execPath, [join(root, 'scripts', 'gate-local.mjs'), ...extraArgs], {
      cwd: root,
      env,
      windowsHide: true,
    });
    let stdout = '';
    let stderr = '';
    child.stdout.on('data', (chunk) => (stdout += chunk));
    child.stderr.on('data', (chunk) => (stderr += chunk));
    child.on('error', reject);
    child.on('close', (code) => resolve({ code, stdout, stderr }));
  });
}

async function aged(dir, ageMs) {
  await mkdir(dir);
  await writeFile(join(dir, 'file'), 'x');
  const when = new Date(Date.now() - ageMs);
  await utimes(dir, when, when);
}

test('concurrent gate runs keep separate log dirs, and a start sweeps only stale gate dirs', async (t) => {
  const root = await stubbedCheckout(t);
  const tempRoot = await mkdtemp(join(tmpdir(), 'easyhub-gate-local-temp-'));
  t.after(() => rm(tempRoot, { recursive: true, force: true }));
  await aged(join(tempRoot, 'easyhub-gate-local-stale'), 4 * DAY_MS);
  await aged(join(tempRoot, 'easyhub-gate-resources-stale'), 4 * DAY_MS);
  await aged(join(tempRoot, 'easyhub-gate-local-fresh'), DAY_MS);

  const runs = await Promise.all([runGate(root, tempRoot), runGate(root, tempRoot)]);
  const logDirs = runs.map((run) => {
    assert.equal(run.code, 0, run.stdout);
    return /logs: (.+)$/m.exec(run.stdout)[1];
  });
  assert.notEqual(logDirs[0], logDirs[1]);
  for (const [index, run] of runs.entries()) {
    // Every summary line names a log inside this run's own directory, and it
    // exists: one per lane (four test lanes, desktop, packages).
    const printed = [...run.stdout.matchAll(/^PASS {2}\S+ {2}\S+ \(.+?\) {2}(.+)$/gm)].map((match) => match[1]);
    assert.equal(printed.length, 6, run.stdout);
    const names = await readdir(logDirs[index]);
    assert.equal(names.length, 6);
    assert.ok(names.includes('packages.log'), 'the package typecheck has a recorded gate result');
    for (const path of printed)
      assert.ok(path.startsWith(logDirs[index]) && names.includes(path.split(/[\\/]/).at(-1)));
  }
  // Stale gate dirs are gone; the fresh one, both runs' log dirs remain, and
  // the per-run resources dirs were removed by their runs.
  assert.deepEqual(
    (await readdir(tempRoot)).filter((name) => name.startsWith('easyhub-gate-')).sort(),
    ['easyhub-gate-local-fresh', ...logDirs.map((dir) => dir.split(/[\\/]/).at(-1))].sort()
  );
});

test('missing node_modules fails fast with an actionable setup hint before starting shards', async (t) => {
  const root = await stubbedCheckout(t);
  const tempRoot = await mkdtemp(join(tmpdir(), 'easyhub-gate-local-deps-'));
  t.after(() => rm(tempRoot, { recursive: true, force: true }));
  await writeFile(
    join(root, 'package.json'),
    JSON.stringify({
      devDependencies: { tsx: '^4.0.0' },
      scripts: {
        'typecheck:packages': 'node -e 0',
        test: 'node scripts/test.mjs',
        'test:slow': 'node scripts/test.mjs --lane slow',
      },
    })
  );
  const run = await runGate(root, tempRoot);
  assert.equal(run.code, 1);
  assert.match(run.stderr, /missing installed dependencies \(node_modules\)/);
  assert.match(run.stderr, /npm run setup/);
  assert.equal(run.stdout, '');
});

test('desktop pretest runs before test shards and stops the gate when it fails', async (t) => {
  const root = await stubbedCheckout(t);
  const tempRoot = await mkdtemp(join(tmpdir(), 'easyhub-gate-local-pretest-'));
  t.after(() => rm(tempRoot, { recursive: true, force: true }));
  const marker = join(root, 'pretest-ran.txt');
  await mkdir(join(root, 'apps', 'desktop', 'scripts'), { recursive: true });
  await writeFile(
    join(root, 'apps', 'desktop', 'scripts', 'stub-pretest.mjs'),
    `import { writeFileSync } from 'node:fs';\nwriteFileSync(${JSON.stringify(marker)}, 'ok');\n`
  );
  await writeFile(
    join(root, 'apps', 'desktop', 'package.json'),
    JSON.stringify({
      scripts: {
        pretest: 'node scripts/stub-pretest.mjs',
        build: 'node -e 0',
        test: 'node ../../scripts/test.mjs',
        'test:slow': 'node ../../scripts/test.mjs --lane slow',
      },
    })
  );
  const okRun = await runGate(root, tempRoot);
  assert.equal(okRun.code, 0, okRun.stderr);
  assert.equal(await readFile(marker, 'utf8'), 'ok');

  await writeFile(join(root, 'apps', 'desktop', 'scripts', 'stub-pretest.mjs'), 'process.exit(1);\n');
  const failRun = await runGate(root, tempRoot);
  assert.equal(failRun.code, 1);
  assert.match(failRun.stderr, /pre-check failed: \(apps\/desktop\) node scripts\/stub-pretest\.mjs/);
  assert.equal(failRun.stdout, '');
});

test('a failed command unit prints its log tail inline in the summary', async (t) => {
  const root = await stubbedCheckout(t);
  const tempRoot = await mkdtemp(join(tmpdir(), 'easyhub-gate-local-cmdfail-'));
  t.after(() => rm(tempRoot, { recursive: true, force: true }));
  await writeFile(
    join(root, 'package.json'),
    JSON.stringify({
      scripts: {
        'typecheck:packages':
          'node -e "console.error(\'src/example.ts(1,1): error TS2322: bad type\'); process.exit(2)"',
        test: 'node scripts/test.mjs',
        'test:slow': 'node scripts/test.mjs --lane slow',
      },
    })
  );
  const run = await runGate(root, tempRoot);
  assert.equal(run.code, 1);
  assert.match(run.stdout, /^FAIL {2}packages\b/m);
  assert.match(run.stdout, /error TS2322: bad type/);
});

test('machine-paths pre-check runs in a git checkout and stops the gate on failure', async (t) => {
  const root = await stubbedCheckout(t);
  const tempRoot = await mkdtemp(join(tmpdir(), 'easyhub-gate-local-git-'));
  t.after(() => rm(tempRoot, { recursive: true, force: true }));
  const init = spawnSync('git', ['init', '-q'], { cwd: root, encoding: 'utf8', windowsHide: true });
  assert.equal(init.status, 0, init.stderr);

  const marker = join(root, 'machine-paths-ran.txt');
  await writeFile(
    join(root, 'scripts', 'check-machine-paths.mjs'),
    `import { writeFileSync } from 'node:fs';\nwriteFileSync(${JSON.stringify(marker)}, 'checked');\n`
  );
  const okRun = await runGate(root, tempRoot);
  assert.equal(okRun.code, 0, okRun.stderr);
  assert.equal(await readFile(marker, 'utf8'), 'checked');

  await writeFile(
    join(root, 'scripts', 'check-machine-paths.mjs'),
    "console.error('[machine-paths] leaked path'); process.exit(1);\n"
  );
  const failRun = await runGate(root, tempRoot);
  assert.equal(failRun.code, 1);
  assert.match(failRun.stderr, /\[machine-paths\] leaked path/);
  assert.match(failRun.stderr, /pre-check failed: node scripts\/check-machine-paths\.mjs/);
  assert.equal(failRun.stdout, '');
});

test('skip parity runs check-skips.mjs on lane receipts and fails gate:local on unreviewed skips', async (t) => {
  const root = await stubbedCheckout(t);
  const tempRoot = await mkdtemp(join(tmpdir(), 'easyhub-gate-local-skips-'));
  t.after(() => rm(tempRoot, { recursive: true, force: true }));
  const git = (...args) =>
    spawnSync('git', ['-c', 'user.name=test', '-c', 'user.email=test@example.com', ...args], {
      cwd: root,
      encoding: 'utf8',
      windowsHide: true,
    });
  assert.equal(git('init', '-q').status, 0);
  assert.equal(git('commit', '-q', '--allow-empty', '-m', 'init').status, 0);

  await mkdir(join(root, 'scripts', 'ci', 'coverage'), { recursive: true });
  for (const name of ['check-skips.mjs', 'receipt.mjs']) {
    await copyFile(join(here, 'ci', name), join(root, 'scripts', 'ci', name));
  }
  for (const name of ['evidence.mjs', 'exceptions.mjs', 'ids.mjs', 'plan.mjs']) {
    await copyFile(join(here, 'ci', 'coverage', name), join(root, 'scripts', 'ci', 'coverage', name));
  }
  await writeFile(
    join(root, 'scripts', 'ci', 'coverage', 'plan.json'),
    JSON.stringify({
      v: 1,
      owners: { classifier: 'test', routing: 'test', exceptions: 'test' },
      legs: [],
      routes: [],
      classes: [],
    })
  );
  const reviewedOs = process.platform === 'darwin' ? 'macos' : process.platform === 'win32' ? 'windows' : 'linux';
  await writeFile(
    join(root, 'scripts', 'ci', 'coverage', 'exceptions.json'),
    JSON.stringify({
      v: 1,
      exceptions: [
        {
          id: ['node', 'stub.test.mjs', 'reviewed skip'],
          platform: reviewedOs,
          kind: 'skip',
          reasonCode: 'uncoded',
          reasonText: 'reviewed reason',
          owner: 'test',
          reason: 'reviewed fixture',
          replacement: { kind: 'none', reason: 'fixture' },
        },
      ],
    })
  );
  await writeFile(
    join(root, 'scripts', 'test.mjs'),
    [
      "import { readFileSync } from 'node:fs';",
      "import { resolve } from 'node:path';",
      "import { fileURLToPath } from 'node:url';",
      "import { appendPart, beginReceipt, finishReceipt } from './ci/receipt.mjs';",
      "const slow = process.argv.includes('slow');",
      "if (process.argv.includes('--list')) {",
      "  console.log(slow ? 'slow  stub.slow.test.mjs' : 'fast  stub.test.mjs');",
      '  process.exit(0);',
      '}',
      'const receipt = process.env.EASYHUB_RECEIPT;',
      'if (receipt) {',
      "  const mode = readFileSync(new URL('./skip-mode.txt', import.meta.url), 'utf8').trim();",
      "  beginReceipt(receipt, 'node');",
      '  const records = [',
      "    { kind: 'case', id: ['node', slow ? 'stub.slow.test.mjs' : 'stub.test.mjs', 'ok'], status: 'pass' },",
      '  ];',
      "  if (!slow && resolve(process.cwd()) === resolve(fileURLToPath(new URL('..', import.meta.url)))) {",
      "    if (mode === 'reviewed') {",
      "      records.push({ kind: 'case', id: ['node', 'stub.test.mjs', 'reviewed skip'], status: 'skip', reasonCode: 'uncoded', reasonText: 'reviewed reason' });",
      "    } else if (mode === 'unreviewed') {",
      "      records.push({ kind: 'case', id: ['node', 'stub.test.mjs', 'accidental skip'], status: 'skip', reasonCode: 'uncoded', reasonText: 'wip' });",
      '    }',
      '  }',
      '  appendPart(receipt, { records });',
      '  finishReceipt(receipt, 0);',
      '}',
    ].join('\n')
  );

  await writeFile(join(root, 'scripts', 'skip-mode.txt'), 'reviewed');
  const reviewedRun = await runGate(root, tempRoot);
  assert.equal(reviewedRun.code, 0, `${reviewedRun.stdout}\n${reviewedRun.stderr}`);

  await writeFile(join(root, 'scripts', 'skip-mode.txt'), 'unreviewed');
  const unreviewedRun = await runGate(root, tempRoot);
  if (process.platform === 'win32') {
    assert.equal(unreviewedRun.code, 0);
    assert.match(unreviewedRun.stdout, /Skip-check omitted on win32/);
  } else {
    assert.equal(unreviewedRun.code, 1, `${unreviewedRun.stdout}\n${unreviewedRun.stderr}`);
    assert.match(unreviewedRun.stdout, /^FAIL {2}runtime\b/m);
    assert.match(unreviewedRun.stdout, /accidental skip.*has no reviewed exception/);
  }

  const remainingReceiptDirs = (await readdir(tempRoot)).filter((name) => name.startsWith('easyhub-gate-receipts-'));
  assert.deepEqual(remainingReceiptDirs, []);
});

test('--with-rust runs check:rustfmt and lint:rust as a gate unit and surfaces compile errors', async (t) => {
  const root = await stubbedCheckout(t);
  const tempRoot = await mkdtemp(join(tmpdir(), 'easyhub-gate-local-rust-'));
  t.after(() => rm(tempRoot, { recursive: true, force: true }));
  const marker = join(root, 'rust-lint-ran.txt');
  await writeFile(
    join(root, 'scripts', 'stub-lint-rust.mjs'),
    `import { writeFileSync } from 'node:fs';\nwriteFileSync(${JSON.stringify(marker)}, 'ok');\n`
  );
  await writeFile(
    join(root, 'package.json'),
    JSON.stringify({
      scripts: {
        'typecheck:packages': 'node -e 0',
        'check:rustfmt': 'node -e 0',
        'lint:rust': 'node scripts/stub-lint-rust.mjs',
        test: 'node scripts/test.mjs',
        'test:slow': 'node scripts/test.mjs --lane slow',
      },
    })
  );

  const okRun = await runGate(root, tempRoot, ['--with-rust']);
  assert.equal(okRun.code, 0, `${okRun.stdout}\n${okRun.stderr}`);
  assert.equal(await readFile(marker, 'utf8'), 'ok');
  assert.match(okRun.stdout, /^PASS {2}rust-lint\b/m);

  await writeFile(
    join(root, 'scripts', 'stub-lint-rust.mjs'),
    "console.error('error[E0063]: missing field custom_vocabulary in initializer'); process.exit(1);\n"
  );

  const failRun = await runGate(root, tempRoot, ['--with-rust']);
  assert.equal(failRun.code, 1);
  assert.match(failRun.stdout, /^FAIL {2}rust-lint\b/m);
  assert.match(failRun.stdout, /error\[E0063\]: missing field custom_vocabulary/);
});
