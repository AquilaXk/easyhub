import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { cpSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';
import { fileURLToPath } from 'node:url';

const desktopDir = fileURLToPath(new URL('..', import.meta.url));
const repoDir = join(desktopDir, '..', '..');
const target = join('native', 'core', 'crates', 'easyhub-core-api', 'assets', 'login-logo.svg');
const master = join('design', 'brand', 'easyhub-ribbon.svg');

function tempTree() {
  const root = mkdtempSync(join(tmpdir(), 'login-logo-'));
  const scripts = join(root, 'apps', 'desktop', 'scripts');
  mkdirSync(scripts, { recursive: true });
  mkdirSync(join(root, target, '..'), { recursive: true });
  for (const file of ['generate-login-logo.mjs', 'brand-svg.mjs']) {
    cpSync(join(desktopDir, 'scripts', file), join(scripts, file));
  }
  cpSync(join(repoDir, 'design', 'brand'), join(root, 'design', 'brand'), { recursive: true });
  cpSync(join(repoDir, target), join(root, target));
  return root;
}

function generate(root, ...args) {
  const result = spawnSync(
    process.execPath,
    [join(root, 'apps', 'desktop', 'scripts', 'generate-login-logo.mjs'), ...args],
    { encoding: 'utf8' }
  );
  assert.ifError(result.error);
  return result;
}

// The Rust login page inlines its committed SVG asset, not the master, so an edit to the master without syncing the asset
// must fail here. The asset is the master document byte for byte, which is exact pixel identity; any drift in the old
// monochrome glyph would otherwise reach the browser page.
test('the committed login logo is the ribbon master and carries no old glyph', () => {
  const result = generate(repoDir, '--check');
  assert.equal(result.status, 0, result.stdout + result.stderr);
  const asset = readFileSync(join(repoDir, target), 'utf8');
  const svg = readFileSync(join(repoDir, master), 'utf8');
  assert.equal(asset, svg, 'login logo renders the same pixels as the ribbon master');
  assert.match(asset, /id="main-grad"/);
  assert.match(asset, /id="mid-grad"/);
  assert.match(asset, /aria-label="EasyHub ribbon"/);
  assert.doesNotMatch(asset, /M32\.37|10 14\.8 76 66\.4|#0A0A0A|M396\.800923|viewBox="0 0 1024 1024"/);
});

test('drift in the committed asset or the SVG master fails --check and regeneration repairs it', () => {
  const root = tempTree();
  try {
    assert.equal(generate(root, '--check').status, 0);

    const committed = readFileSync(join(root, target), 'utf8');
    writeFileSync(join(root, target), committed.replace('#4F46E5', '#4F46E6'));
    const assetDrift = generate(root, '--check');
    assert.equal(assetDrift.status, 1);
    assert.match(assetDrift.stderr, /is out of date/);
    assert.equal(generate(root).status, 0);
    assert.equal(readFileSync(join(root, target), 'utf8'), committed);
    assert.equal(generate(root, '--check').status, 0);

    const svg = readFileSync(join(root, master), 'utf8');
    writeFileSync(join(root, master), svg.replace('#F95715', '#F95716'));
    const masterDrift = generate(root, '--check');
    assert.equal(masterDrift.status, 1);
    assert.match(masterDrift.stderr, /is out of date/);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test('a master outside the shared SVG parser subset is rejected', () => {
  const root = tempTree();
  try {
    const svg = readFileSync(join(root, master), 'utf8');
    writeFileSync(join(root, master), svg.replace('<g>', '<g transform="translate(1 1)">'));
    const result = generate(root, '--check');
    assert.equal(result.status, 1);
    assert.match(result.stderr, /transform/);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});
