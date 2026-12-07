import assert from 'node:assert/strict';
import { existsSync, readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import test from 'node:test';
import { fileURLToPath } from 'node:url';

import * as sdk from '../src/index.ts';

const pkgDir = dirname(fileURLToPath(new URL('../package.json', import.meta.url)));

test('package.json declares SDK metadata and every exported subpath target exists', () => {
  const pkg = JSON.parse(readFileSync(join(pkgDir, 'package.json'), 'utf8'));
  assert.equal(pkg.name, '@easyhub/protocol-client');
  assert.equal(pkg.license, 'Apache-2.0');
  assert.equal(pkg.type, 'module');
  assert.equal(pkg.types, './src/index.ts');
  assert.ok(Array.isArray(pkg.files) && pkg.files.includes('src/'));
  assert.ok(pkg.exports && typeof pkg.exports === 'object');

  for (const [subpath, target] of Object.entries(pkg.exports)) {
    if (typeof target === 'string') {
      assert.ok(existsSync(join(pkgDir, target)), `missing export target for ${subpath}: ${target}`);
      continue;
    }
    const spec = target as { types?: string; default?: string };
    assert.ok(spec.types && existsSync(join(pkgDir, spec.types)), `missing types target for ${subpath}`);
    assert.ok(spec.default && existsSync(join(pkgDir, spec.default)), `missing default target for ${subpath}`);
  }
});

test('root SDK entrypoint exports connect, method table lookups, health monitor, and state reducers', () => {
  assert.equal(typeof sdk.connect, 'function');
  assert.equal(typeof sdk.ClientFailure, 'function');
  assert.equal(typeof sdk.methodInfo, 'function');
  assert.equal(typeof sdk.isKnownNotification, 'function');
  assert.equal(typeof sdk.isOfferedRequest, 'function');
  assert.equal(typeof sdk.LinkHealth, 'function');
  assert.equal(typeof sdk.sessionReducer, 'object');
  assert.equal(typeof sdk.sessionReducer.initial, 'function');
  assert.equal(typeof sdk.sessionReducer.apply, 'function');
  assert.equal(typeof sdk.MockConn, 'function');
  assert.equal(typeof sdk.MockNetwork, 'function');

  const threadList = sdk.methodInfo('thread/list');
  assert.ok(threadList, 'thread/list must exist in method table');
  assert.equal(threadList.mutation, false);

  const turnStart = sdk.methodInfo('turn/start');
  assert.ok(turnStart, 'turn/start must exist in method table');
  assert.equal(turnStart.mutation, true);
  assert.equal(sdk.methodInfo('nonexistent/method'), undefined);
});
