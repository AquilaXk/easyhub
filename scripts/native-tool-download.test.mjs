import assert from 'node:assert/strict';
import test from 'node:test';

import {
  NATIVE_TOOL_KINDS,
  NATIVE_TOOL_PLATFORM_KEYS,
  nativeToolAssetName,
  nativeToolAssetUrl,
  nativeToolInstalledName,
  nativeToolPlatformAssets,
} from './native-tool-download.mjs';

// Independent literals: the published asset names for the complete kind x platform matrix.
const GRAPH_FILES = {
  'darwin-arm64': 'easyhub-graph-darwin-arm64',
  'darwin-x64': 'easyhub-graph-darwin-x64',
  'linux-arm64': 'easyhub-graph-linux-arm64',
  'linux-x64': 'easyhub-graph-linux-x64',
  'win32-x64': 'easyhub-graph-win32-x64.exe',
};
const PATCH_FILES = {
  'darwin-arm64': 'easyhub-patch-darwin-arm64',
  'darwin-x64': 'easyhub-patch-darwin-x64',
  'linux-arm64': 'easyhub-patch-linux-arm64',
  'linux-x64': 'easyhub-patch-linux-x64',
  'win32-x64': 'easyhub-patch-win32-x64.exe',
};
const SPAWN_FILES = {
  'darwin-arm64': 'easyhub-spawn-darwin-arm64',
  'darwin-x64': 'easyhub-spawn-darwin-x64',
  'linux-arm64': 'easyhub-spawn-linux-arm64',
  'linux-x64': 'easyhub-spawn-linux-x64',
  'win32-x64': 'easyhub-spawn-win32-x64.exe',
};
const PUBLISHED = { graph: GRAPH_FILES, patch: PATCH_FILES, spawn: SPAWN_FILES };

test('native tool asset names match the published matrix for every kind and platform', () => {
  assert.deepEqual([...NATIVE_TOOL_KINDS], ['graph', 'patch', 'spawn']);
  assert.deepEqual([...NATIVE_TOOL_PLATFORM_KEYS], Object.keys(PATCH_FILES));
  for (const kind of NATIVE_TOOL_KINDS) {
    assert.deepEqual(nativeToolPlatformAssets(kind), PUBLISHED[kind], kind);
    for (const [key, file] of Object.entries(PUBLISHED[kind])) {
      const [platform, arch] = key.split('-');
      assert.equal(nativeToolAssetName(kind, { platform, arch }), file, `${kind} ${key}`);
    }
  }
});

test('native tool install names, asset names and URLs follow the release layout', () => {
  assert.equal(nativeToolAssetName('patch', { platform: 'win32', arch: 'x64' }), 'easyhub-patch-win32-x64.exe');
  assert.equal(nativeToolAssetName('graph', { platform: 'darwin', arch: 'arm64' }), 'easyhub-graph-darwin-arm64');
  assert.equal(nativeToolInstalledName('spawn', { platform: 'linux', arch: 'x64' }), 'easyhub-spawn');
  assert.equal(nativeToolInstalledName('spawn', { platform: 'win32', arch: 'x64' }), 'easyhub-spawn.exe');
  assert.equal(
    nativeToolAssetUrl('patch', '1.2.3', { platform: 'linux', arch: 'arm64' }),
    'https://github.com/AquilaXk/easyhub/releases/download/patch-v1.2.3/easyhub-patch-linux-arm64'
  );
});
