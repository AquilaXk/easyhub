import assert from 'node:assert/strict';
import { mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';

import {
  canonicalJson,
  CheckpointStore,
  describeOutput,
  hashFileList,
  hashTree,
  runCheckpointed,
} from './checkpoint.mjs';

async function withTemp(run) {
  const dir = await mkdtemp(join(tmpdir(), 'easyhub-e2e-checkpoint-'));
  try {
    await run(dir);
  } finally {
    await rm(dir, { recursive: true, force: true });
  }
}

/** A step that writes `content` to `output` and reports ok; `calls` counts how often it ran. */
function stepWriting(output, content, calls) {
  return async () => {
    calls.count += 1;
    await writeFile(output, content);
    return { ok: true, code: 0 };
  };
}

test('canonicalJson ignores key order', () => {
  assert.equal(canonicalJson({ b: 1, a: [2, { d: 4, c: 3 }] }), canonicalJson({ a: [2, { c: 3, d: 4 }], b: 1 }));
  assert.notEqual(canonicalJson({ a: 1 }), canonicalJson({ a: 2 }));
});

test('hashFileList follows content and file list, not timestamps, and records a missing file', async () => {
  await withTemp(async (dir) => {
    await writeFile(join(dir, 'a.txt'), 'one');
    const first = await hashFileList(dir, ['a.txt']);
    await writeFile(join(dir, 'a.txt'), 'one');
    assert.equal(await hashFileList(dir, ['a.txt']), first);
    await writeFile(join(dir, 'a.txt'), 'two');
    assert.notEqual(await hashFileList(dir, ['a.txt']), first);
    assert.notEqual(await hashFileList(dir, ['a.txt', 'gone.txt']), await hashFileList(dir, ['a.txt']));
  });
});

test('hashTree counts the files it hashes and honours the ignore callback', async () => {
  await withTemp(async (dir) => {
    await writeFile(join(dir, 'keep.txt'), 'k');
    await writeFile(join(dir, 'skip.log'), 's');
    const all = await hashTree(dir);
    const filtered = await hashTree(dir, { ignore: (_rel, name) => name.endsWith('.log') });
    assert.equal(all.fileCount, 2);
    assert.equal(filtered.fileCount, 1);
    assert.notEqual(all.digest, filtered.digest);
  });
});

test('describeOutput fails on a missing output so a step that produced nothing is never recorded', async () => {
  await withTemp(async (dir) => {
    await assert.rejects(describeOutput({ kind: 'file', path: join(dir, 'none') }), /declared output missing/);
  });
});

test('a step is skipped only while its inputs and its output are unchanged', async () => {
  await withTemp(async (dir) => {
    const output = join(dir, 'out.bin');
    const store = new CheckpointStore(join(dir, 'cache'));
    const calls = { count: 0 };
    const logs = [];
    const run = (descriptor, resume = true) =>
      runCheckpointed({
        store,
        stepId: 'build',
        descriptor,
        outputs: [{ kind: 'file', path: output }],
        resume,
        log: (line) => logs.push(line),
        execute: stepWriting(output, 'built', calls),
      });

    assert.equal((await run({ tree: 'v1' })).skipped, false);
    assert.equal((await run({ tree: 'v1' })).skipped, true, 'same inputs, same output: skipped');
    assert.equal(calls.count, 1);

    assert.equal((await run({ tree: 'v2' })).skipped, false, 'changed input: runs');
    assert.equal((await run({ tree: 'v2' }, false)).skipped, false, 'resume off: runs');
    assert.equal(calls.count, 3);

    await writeFile(output, 'tampered');
    assert.equal((await run({ tree: 'v2' })).skipped, false, 'changed output: runs');
    assert.equal(await readFile(output, 'utf8'), 'built');
    assert.ok(logs.some((line) => line.startsWith('[skip] build')));
    assert.ok(logs.some((line) => line.includes('output changed since marker')));
  });
});

test('a failed step leaves no marker, so the next run executes it again', async () => {
  await withTemp(async (dir) => {
    const output = join(dir, 'out.bin');
    const store = new CheckpointStore(join(dir, 'cache'));
    let attempts = 0;
    const base = {
      store,
      stepId: 'build',
      descriptor: {},
      outputs: [{ kind: 'file', path: output }],
      resume: true,
      log: () => {},
    };
    const failed = await runCheckpointed({
      ...base,
      execute: async () => {
        attempts += 1;
        return { ok: false, code: 2 };
      },
    });
    assert.equal(failed.skipped, false);
    assert.equal(await store.read('build'), null);
    await runCheckpointed({
      ...base,
      execute: async () => {
        attempts += 1;
        await writeFile(output, 'x');
        return { ok: true, code: 0 };
      },
    });
    assert.equal(attempts, 2);
    assert.notEqual(await store.read('build'), null);
  });
});

test('a step that reports success without producing its declared output is an error, not a checkpoint', async () => {
  await withTemp(async (dir) => {
    const store = new CheckpointStore(join(dir, 'cache'));
    await assert.rejects(
      runCheckpointed({
        store,
        stepId: 'build',
        descriptor: {},
        outputs: [{ kind: 'file', path: join(dir, 'never-written') }],
        resume: true,
        log: () => {},
        execute: async () => ({ ok: true, code: 0 }),
      }),
      /declared output missing/
    );
    assert.equal(await store.read('build'), null);
  });
});

test('a marker of another format or another step is ignored', async () => {
  await withTemp(async (dir) => {
    const store = new CheckpointStore(dir);
    await writeFile(join(dir, 'build.json'), JSON.stringify({ format: 99, stepId: 'build', outputs: [] }));
    assert.equal(await store.read('build'), null);
    await writeFile(join(dir, 'build.json'), '{ not json');
    assert.equal(await store.read('build'), null);
  });
});
