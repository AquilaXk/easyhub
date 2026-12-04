import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { readFile } from 'node:fs/promises';
import test from 'node:test';

import {
  validateGraphManifest,
  validateRuntimeManifest,
  verifyAssetDownloads,
} from './verify-release-assets.mjs';

const read = (path) => readFile(new URL(`../${path}`, import.meta.url), 'utf8');
const TOOLS = 'src/runtime/agent/orchestrator/tools';

test('the bundled graph and runtime manifests are what a release may ship', async () => {
  const [graph, runtime, pkg] = await Promise.all([
    read(`${TOOLS}/graph-manifest.json`),
    read('src/runtime/memory/data/runtime-manifest.json'),
    read('package.json'),
  ]);
  validateGraphManifest(JSON.parse(graph), JSON.parse(pkg));
  validateRuntimeManifest(JSON.parse(runtime));
});

test('a manifest that points an asset away from its own release is refused', async () => {
  const manifest = JSON.parse(await read(`${TOOLS}/graph-manifest.json`));
  const pkg = JSON.parse(await read('package.json'));
  manifest.assets['linux-x64'].url = 'https://example.com/easyhub-graph-linux-x64';
  assert.throws(() => validateGraphManifest(manifest, pkg), /linux-x64: graph asset URL must be/);
});

const body = (text) => ({ ok: true, status: 200, body: new Response(text).body });
const sha = (text) => createHash('sha256').update(text).digest('hex');

test('an asset is accepted only when the bytes that arrive have the manifest sha256', async () => {
  const fetchImpl = async () => body('payload');
  await verifyAssetDownloads({ a: { url: 'https://x/a', sha256: sha('payload') } }, { fetchImpl, attempts: 1 });
  await assert.rejects(
    verifyAssetDownloads({ a: { url: 'https://x/a', sha256: sha('other') } }, { fetchImpl, attempts: 1 }),
    /a: verification failed after 1 attempts: sha256 mismatch/
  );
});
