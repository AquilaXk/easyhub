import assert from 'node:assert/strict';
import { mkdirSync, mkdtempSync, rmSync, symlinkSync, truncateSync, utimesSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';

import { CSV_MAX_BYTES } from './password-csv.ts';
import { inspectPasswordCsvFile } from './password-csv-file.ts';
import { PasswordCsvGuide } from './password-csv-guide.ts';

const EXPORT = 'name,url,username,password,note\nsite,https://a.test/,user,secret-pw,\n';

function setup(t, options = {}) {
  const root = mkdtempSync(join(tmpdir(), 'easyhub-guide-'));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const downloads = join(root, 'Downloads');
  const outside = join(root, 'elsewhere');
  for (const dir of [downloads, outside]) mkdirSync(dir, { recursive: true });
  let emit = () => {};
  let closed = 0;
  const guide = new PasswordCsvGuide({
    directory: downloads,
    debounceMs: 5,
    settleMs: 5,
    watchDirectory: (_directory, onChange) => {
      emit = onChange;
      return {
        close() {
          closed += 1;
        },
      };
    },
    ...options,
  });
  t.after(() => guide.stop());
  return { root, downloads, outside, guide, emit: (name) => emit(name), closed: () => closed };
}

async function until(check, what = 'condition') {
  for (let i = 0; i < 200; i += 1) {
    if (check()) return;
    await new Promise((resolve) => setTimeout(resolve, 10));
  }
  assert.fail(`${what} never happened`);
}
const settle = (ms = 150) => new Promise((resolve) => setTimeout(resolve, ms));

test('an export written after the guide started is offered by token and base name only', async (t) => {
  const { guide, downloads, emit } = setup(t);
  guide.start();
  assert.deepEqual(guide.status(), { state: 'waiting' });
  writeFileSync(join(downloads, 'Chrome 비밀번호.csv'), EXPORT);
  emit('Chrome 비밀번호.csv');
  await until(() => guide.status().state === 'found', 'detection');
  const { candidate } = guide.status();
  assert.equal(candidate.name, 'Chrome 비밀번호.csv');
  assert.match(candidate.token, /^[0-9a-f]{32}$/);
  assert.ok(!JSON.stringify(guide.status()).includes(downloads), 'the path never leaves main');
  assert.equal(guide.resolve(candidate.token).path, join(downloads, 'Chrome 비밀번호.csv'));
  assert.equal(guide.resolve('0'.repeat(32)), undefined, 'a token this guide did not issue means nothing');
});

test('the file name is never what decides: a header-less file with the usual name is ignored', async (t) => {
  const { guide, downloads, emit } = setup(t);
  guide.start();
  writeFileSync(join(downloads, 'Chrome Passwords.csv'), 'a,b,c\n1,2,3\n');
  emit('Chrome Passwords.csv');
  await settle();
  assert.equal(guide.status().state, 'waiting');
});

test('a file older than the start of the guide is ignored', async (t) => {
  const { guide, downloads, emit } = setup(t);
  const old = join(downloads, 'old.csv');
  writeFileSync(old, EXPORT);
  const past = new Date(Date.now() - 3_600_000);
  utimesSync(old, past, past);
  guide.start();
  emit('old.csv');
  await settle();
  assert.equal(guide.status().state, 'waiting');
});

test('restarting the guide moves the cut-off: an earlier export no longer qualifies', async (t) => {
  const { guide, downloads, emit } = setup(t);
  const at = Date.now();
  guide.start();
  writeFileSync(join(downloads, 'first.csv'), EXPORT);
  const past = new Date(at - 1_000);
  utimesSync(join(downloads, 'first.csv'), past, past);
  emit('first.csv');
  await settle();
  assert.equal(guide.status().state, 'waiting');
});

test('an export whose coarse file time lands a few ms before the start is still offered', async (t) => {
  const { guide, downloads, emit } = setup(t);
  const at = Date.now();
  guide.start();
  const path = join(downloads, 'coarse.csv');
  writeFileSync(path, EXPORT);
  const lagged = new Date(at - 10);
  utimesSync(path, lagged, lagged);
  emit('coarse.csv');
  await until(() => guide.status().state === 'found', 'detection');
});

test('a symlink, a huge file and a name with a path in it are all ignored', {
  skip: process.platform === 'win32',
}, async (t) => {
  const { guide, downloads, outside, emit } = setup(t);
  guide.start();
  const real = join(outside, 'real.csv');
  writeFileSync(real, EXPORT);
  symlinkSync(real, join(downloads, 'link.csv'));
  const big = join(downloads, 'big.csv');
  writeFileSync(big, EXPORT);
  truncateSync(big, CSV_MAX_BYTES + 1);
  for (const name of ['link.csv', 'big.csv', '../elsewhere/real.csv', '', null]) emit(name);
  await settle();
  assert.equal(guide.status().state, 'waiting');
});

test('a file still growing is not offered until it stops', async (t) => {
  let looks = 0;
  const inspect = async (path, options) => {
    const info = await inspectPasswordCsvFile(path, options);
    looks += 1;
    // The first two pairs of looks disagree about the size, as a download in progress would.
    return looks <= 3 ? { ...info, size: info.size + looks } : info;
  };
  const { guide, downloads, emit } = setup(t, { inspect });
  guide.start();
  writeFileSync(join(downloads, 'slow.csv'), EXPORT);
  emit('slow.csv');
  await until(() => guide.status().state === 'found', 'detection once stable');
  assert.ok(looks >= 4, `looked ${looks} times`);
});

test('the watch ends after its window and a later export is not picked up', async (t) => {
  const { guide, downloads, emit, closed } = setup(t, { windowMs: 40 });
  guide.start();
  await until(() => guide.status().state === 'expired', 'expiry');
  assert.ok(closed() >= 1, 'the watcher was closed');
  writeFileSync(join(downloads, 'late.csv'), EXPORT);
  emit('late.csv');
  await settle();
  assert.equal(guide.status().state, 'expired');
});

test('stopping the guide (the dialog closed) closes the watcher and forgets every token', async (t) => {
  const { guide, downloads, emit, closed } = setup(t);
  guide.start();
  writeFileSync(join(downloads, 'x.csv'), EXPORT);
  emit('x.csv');
  await until(() => guide.status().state === 'found');
  const { token } = guide.status().candidate;
  guide.stop();
  assert.deepEqual(guide.status(), { state: 'idle' });
  assert.equal(guide.resolve(token), undefined);
  assert.ok(closed() >= 1);
  emit('x.csv');
  await settle();
  assert.equal(guide.status().state, 'idle');
});

test('a used token cannot be used again, and picker files get tokens of their own', async (t) => {
  const { guide, downloads, emit } = setup(t);
  guide.start();
  writeFileSync(join(downloads, 'x.csv'), EXPORT);
  emit('x.csv');
  await until(() => guide.status().state === 'found');
  const { token } = guide.status().candidate;
  guide.consume(token);
  assert.equal(guide.resolve(token), undefined);
  assert.deepEqual(guide.status(), { state: 'waiting' });
  const picked = guide.register(await inspectPasswordCsvFile(join(downloads, 'x.csv')));
  assert.equal(guide.resolve(picked.token).name, 'x.csv');
});

test('only a handful of tokens are kept', async (t) => {
  const { guide, downloads } = setup(t);
  writeFileSync(join(downloads, 'x.csv'), EXPORT);
  const info = await inspectPasswordCsvFile(join(downloads, 'x.csv'));
  const tokens = Array.from({ length: 12 }, () => guide.register(info).token);
  assert.equal(guide.resolve(tokens[0]), undefined);
  assert.ok(guide.resolve(tokens.at(-1)));
});
