import assert from 'node:assert/strict';
import { existsSync, readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import test from 'node:test';
import { fileURLToPath } from 'node:url';

const REPO_ROOT = dirname(dirname(fileURLToPath(import.meta.url)));

test('dprint.json parses as JSON and configures only the markdown plugin for tidy', () => {
  const config = JSON.parse(readFileSync(join(REPO_ROOT, 'dprint.json'), 'utf8'));
  assert.ok(Array.isArray(config.excludes) && config.excludes.length > 0);
  assert.ok(Array.isArray(config.plugins) && config.plugins.length === 1);
  assert.match(config.plugins[0], /markdown-[\d.]+\.wasm$/);
});

test('.taplo.toml explicit [[rule]] include paths all exist in the repository', () => {
  const raw = readFileSync(join(REPO_ROOT, '.taplo.toml'), 'utf8');
  const ruleBlock = /\[\[rule\]\][\s\S]*?include\s*=\s*\[([\s\S]*?)\]/m.exec(raw);
  assert.ok(ruleBlock, 'expected [[rule]] include array in .taplo.toml');
  const paths = [...ruleBlock[1].matchAll(/"([^"]+)"/g)].map((match) => match[1]);
  assert.ok(paths.length > 0, 'expected explicit include entries in .taplo.toml');
  for (const rel of paths) {
    assert.ok(existsSync(join(REPO_ROOT, rel)), `.taplo.toml references missing path: ${rel}`);
  }
});
