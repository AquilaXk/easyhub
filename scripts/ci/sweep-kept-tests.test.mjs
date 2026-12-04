import assert from 'node:assert/strict';
import { join, resolve } from 'node:path';
import test from 'node:test';

import { staleTests } from './sweep-kept-tests.mjs';

test('only the hashed programs the build did not make are stale, in the folders its test programs are in', () => {
  const deps = resolve('target', 'debug', 'deps');
  const metadata = {
    'rust-binaries': {
      a: { 'binary-path': join(deps, 'it-1111111111111111.exe') },
      b: { 'binary-path': join(deps, 'easyhub_js-2222222222222222') },
    },
  };
  const listed = [];
  const stale = staleTests(metadata, (folder) => {
    listed.push(folder);
    return [
      'it-1111111111111111.exe',
      'it-aaaaaaaaaaaaaaaa.exe',
      'easyhub_js-2222222222222222',
      'easyhub_js-bbbbbbbbbbbbbbbb',
      // libraries, dependency files and the programs cargo names without a hash stay
      'libeasyhub_js-cccccccccccccccc.rlib',
      'easyhub_js-bbbbbbbbbbbbbbbb.d',
      'easyhubd.exe',
    ];
  });
  assert.deepEqual(listed, [deps]);
  assert.deepEqual(stale, [join(deps, 'it-aaaaaaaaaaaaaaaa.exe'), join(deps, 'easyhub_js-bbbbbbbbbbbbbbbb')]);
});
