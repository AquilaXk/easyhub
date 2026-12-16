import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { cpSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';
import { fileURLToPath } from 'node:url';

const desktopDir = fileURLToPath(new URL('..', import.meta.url));
const repoDir = join(desktopDir, '..', '..');
const target = join('apps', 'desktop', 'src', 'shared', 'easyhub-ribbon.ts');
const master = join('design', 'brand', 'easyhub-ribbon.svg');

function tempTree() {
  const root = mkdtempSync(join(tmpdir(), 'ribbon-mark-'));
  const scripts = join(root, 'apps', 'desktop', 'scripts');
  mkdirSync(scripts, { recursive: true });
  mkdirSync(join(root, 'apps', 'desktop', 'src', 'shared'), { recursive: true });
  for (const file of ['generate-ribbon-ts.mjs', 'brand-svg.mjs']) {
    cpSync(join(desktopDir, 'scripts', file), join(scripts, file));
  }
  cpSync(join(repoDir, 'design', 'brand'), join(root, 'design', 'brand'), { recursive: true });
  cpSync(join(repoDir, target), join(root, target));
  return root;
}

function generate(root, ...args) {
  const result = spawnSync(
    process.execPath,
    [join(root, 'apps', 'desktop', 'scripts', 'generate-ribbon-ts.mjs'), ...args],
    {
      encoding: 'utf8',
    }
  );
  assert.ifError(result.error);
  return result;
}

// The renderer and the computer-use overlay read the committed data, not the SVG, so an edit to the master
// without regenerating the module must fail here.
test('the committed ribbon data is what the SVG master generates', () => {
  const result = generate(repoDir, '--check');
  assert.equal(result.status, 0, result.stdout + result.stderr);
});

test('drift in the committed data or the SVG master fails --check and regeneration repairs it', () => {
  const root = tempTree();
  try {
    assert.equal(generate(root, '--check').status, 0);

    const committed = readFileSync(join(root, target), 'utf8');
    writeFileSync(join(root, target), committed.replace('#4F46E5', '#4F46E6'));
    const tsDrift = generate(root, '--check');
    assert.equal(tsDrift.status, 1);
    assert.match(tsDrift.stderr, /is out of date/);
    assert.match(tsDrift.stderr, /#4F46E6/);
    assert.equal(generate(root).status, 0);
    assert.equal(readFileSync(join(root, target), 'utf8'), committed);
    assert.equal(generate(root, '--check').status, 0);

    const svg = readFileSync(join(root, master), 'utf8');
    writeFileSync(join(root, master), svg.replace('#F95715', '#F95716'));
    const masterDrift = generate(root, '--check');
    assert.equal(masterDrift.status, 1);
    assert.match(masterDrift.stderr, /#F95716/);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test('an unmapped gradient in the master is rejected', () => {
  const root = tempTree();
  try {
    const svg = readFileSync(join(root, master), 'utf8');
    writeFileSync(join(root, master), svg.replace('url(#mid-grad)', 'url(#bg-grad)'));
    const result = generate(root, '--check');
    assert.equal(result.status, 1);
    assert.match(result.stderr, /unmapped gradient bg-grad/);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});
