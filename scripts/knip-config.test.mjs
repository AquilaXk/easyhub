import assert from 'node:assert/strict';
import { existsSync, readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import test from 'node:test';
import { fileURLToPath } from 'node:url';

const repoRoot = dirname(fileURLToPath(new URL('../package.json', import.meta.url)));

test('knip.json advisory configuration parses and references existing workspace manifests and literal entries', () => {
  const raw = readFileSync(join(repoRoot, 'knip.json'), 'utf8');
  const config = JSON.parse(raw);

  assert.equal(typeof config.workspaces, 'object');
  const requiredWorkspaces = ['.', 'packages/protocol', 'packages/protocol-client', 'apps/desktop', 'apps/mobile', 'apps/relay'];
  for (const ws of requiredWorkspaces) {
    const spec = config.workspaces[ws];
    assert.ok(spec, `missing workspace config for ${ws}`);
    const wsDir = ws === '.' ? repoRoot : join(repoRoot, ws);
    assert.ok(existsSync(join(wsDir, 'package.json')), `workspace manifest missing for ${ws}`);
    assert.ok(Array.isArray(spec.entry) && spec.entry.length > 0, `workspace ${ws} must declare entry points`);
    for (const entry of spec.entry) {
      if (entry.includes('*')) continue;
      assert.ok(existsSync(join(wsDir, entry)), `knip entry missing: ${ws}/${entry}`);
    }
  }
});
