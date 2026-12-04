import assert from 'node:assert/strict';
import test from 'node:test';

import { planRuntimeReleaseTag, selectRuntimeRelease } from './plan-runtime-release-tag.mjs';

const WIN = 'easyhub-runtime-win32-x64-pg16.4-pgvector0.8.2.tar.gz';
const LINUX = 'easyhub-runtime-linux-x64-pg16.4-pgvector0.8.2.tar.gz';

test('a rebuild that would replace an asset of a shipped tag moves to the next patch tag', () => {
  const plan = (requestedTag) =>
    planRuntimeReleaseTag({
      requestedTag,
      shippedTag: 'runtime-v0.1.0',
      neededAssets: [WIN],
      publishedAssets: [WIN, LINUX, 'build-success-win32-x64-old.marker'],
    });
  assert.equal(plan('runtime-v0.1.0'), 'runtime-v0.1.1');
  // An older tag is shipped by older apps too.
  assert.equal(plan('runtime-v0.0.9'), 'runtime-v0.1.1');
});

test('unshipped tags and builds that only add missing assets keep the requested tag', () => {
  assert.equal(
    planRuntimeReleaseTag({
      requestedTag: 'runtime-v0.1.1',
      shippedTag: 'runtime-v0.1.0',
      neededAssets: [WIN],
      publishedAssets: [WIN],
    }),
    'runtime-v0.1.1'
  );
  assert.equal(
    planRuntimeReleaseTag({
      requestedTag: 'runtime-v0.1.0',
      shippedTag: 'runtime-v0.1.0',
      neededAssets: [WIN],
      publishedAssets: [LINUX],
    }),
    'runtime-v0.1.0'
  );
  assert.equal(
    planRuntimeReleaseTag({
      requestedTag: 'runtime-v0.1.0',
      shippedTag: 'runtime-v0.1.0',
      neededAssets: [],
      publishedAssets: [WIN],
    }),
    'runtime-v0.1.0'
  );
});

test('malformed tags are rejected', () => {
  assert.throws(
    () =>
      planRuntimeReleaseTag({
        requestedTag: 'v0.1.0',
        shippedTag: 'runtime-v0.1.0',
        neededAssets: [WIN],
        publishedAssets: [WIN],
      }),
    /invalid runtime release tag: v0\.1\.0/
  );
});

test('an occupied public tag does not prevent a later commit from releasing or resuming its own tag', () => {
  const shipped = { state: 'public', belongsToCommit: false };
  const occupied = { state: 'public', belongsToCommit: false };
  const own = { state: 'public', belongsToCommit: true };
  const plan = (second) =>
    selectRuntimeRelease({
      requested: 'runtime-v0.1.0',
      shipped: 'runtime-v0.1.0',
      inspect: (tag) => ({ 'runtime-v0.1.0': shipped, 'runtime-v0.1.1': occupied, 'runtime-v0.1.2': second })[tag],
    });
  assert.deepEqual(plan({ state: 'none', belongsToCommit: true }), { tag: 'runtime-v0.1.2', mode: 'build' });
  assert.deepEqual(plan(own), { tag: 'runtime-v0.1.2', mode: 'recover' });
});

test('the bundled manifest tag is built as named until a public release carries it', () => {
  const plan = (state) =>
    selectRuntimeRelease({
      requested: 'runtime-v0.1.0',
      shipped: 'runtime-v0.1.0',
      inspect: (tag) =>
        tag === 'runtime-v0.1.0' ? { state, belongsToCommit: state !== 'public' } : { state: 'none', belongsToCommit: true },
    });
  // The first release: no tag, no release. A draft of this commit left by a failed deploy is resumed, not skipped past.
  assert.deepEqual(plan('none'), { tag: 'runtime-v0.1.0', mode: 'build' });
  assert.deepEqual(plan('draft'), { tag: 'runtime-v0.1.0', mode: 'build' });
  // Once public it has shipped: a rebuild moves to the next patch tag.
  assert.deepEqual(plan('public'), { tag: 'runtime-v0.1.1', mode: 'build' });
});
