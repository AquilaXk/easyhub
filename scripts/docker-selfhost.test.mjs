import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import test from 'node:test';
import { fileURLToPath } from 'node:url';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const entrypointPath = path.join(root, 'docker/entrypoint.sh');
const dockerfilePath = path.join(root, 'docker/Dockerfile');
const composePath = path.join(root, 'docker/docker-compose.example.yml');

function makeFakeEasyhubd(dir) {
  const binPath = path.join(dir, 'fake-easyhubd.sh');
  fs.writeFileSync(
    binPath,
    '#!/bin/sh\nprintf "ARGS=%s|BIND=%s|TOKEN_LEN=%d|RUNTIME_ROOT=%s|HOME=%s\\n" "$*" "$EASYHUB_BIND_HOST" "${#EASYHUB_AUTH_TOKEN}" "$EASYHUB_RUNTIME_ROOT" "$EASYHUB_HOME"\n',
    { mode: 0o755 }
  );
  return binPath;
}

function runEntrypoint(env, args = []) {
  return spawnSync('/bin/sh', [entrypointPath, ...args], {
    env: {
      PATH: process.env.PATH ?? '/usr/bin:/bin',
      ...env,
    },
    encoding: 'utf8',
    timeout: 5_000,
  });
}

test('docker entrypoint allows loopback bind without auth token and defaults to serve', { skip: process.platform === 'win32' }, () => {
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'easyhub-docker-test-'));
  try {
    const fakeBin = makeFakeEasyhubd(tmp);
    const res = runEntrypoint({
      EASYHUBD_BIN: fakeBin,
      EASYHUB_BIND_HOST: '127.0.0.1',
      EASYHUB_DATA_DIR: path.join(tmp, 'data'),
    });
    assert.equal(res.status, 0, res.stderr);
    assert.match(res.stdout, /ARGS=serve\|BIND=127\.0\.0\.1\|TOKEN_LEN=0/);
  } finally {
    fs.rmSync(tmp, { recursive: true, force: true });
  }
});

test('docker entrypoint fails closed on non-loopback bind without valid auth token', { skip: process.platform === 'win32' }, () => {
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'easyhub-docker-test-'));
  try {
    const fakeBin = makeFakeEasyhubd(tmp);

    // Missing token
    const missing = runEntrypoint({
      EASYHUBD_BIN: fakeBin,
      EASYHUB_BIND_HOST: '0.0.0.0',
    });
    assert.notEqual(missing.status, 0);
    assert.match(missing.stderr, /Refusing non-loopback bind/);

    // Short token (< 32 chars)
    const shortTok = runEntrypoint({
      EASYHUBD_BIN: fakeBin,
      EASYHUB_BIND_HOST: '0.0.0.0',
      EASYHUB_AUTH_TOKEN: 'too-short-token',
    });
    assert.notEqual(shortTok.status, 0);

    // Token with whitespace
    const spaceTok = runEntrypoint({
      EASYHUBD_BIN: fakeBin,
      EASYHUB_BIND_HOST: '0.0.0.0',
      EASYHUB_AUTH_TOKEN: 'a'.repeat(20) + ' ' + 'b'.repeat(20),
    });
    assert.notEqual(spaceTok.status, 0);

    // Token with non-ASCII bytes
    const nonAsciiTok = runEntrypoint({
      EASYHUBD_BIN: fakeBin,
      EASYHUB_BIND_HOST: '0.0.0.0',
      EASYHUB_AUTH_TOKEN: 'a'.repeat(32) + 'é',
    });
    assert.notEqual(nonAsciiTok.status, 0);

    // Oversized token (> 512 bytes)
    const oversizedTok = runEntrypoint({
      EASYHUBD_BIN: fakeBin,
      EASYHUB_BIND_HOST: '0.0.0.0',
      EASYHUB_AUTH_TOKEN: 'a'.repeat(513),
    });
    assert.notEqual(oversizedTok.status, 0);

    // Multi-line token file must fail closed (never concatenate lines)
    const multiLineFile = path.join(tmp, 'multiline.secret');
    fs.writeFileSync(multiLineFile, `${'a'.repeat(20)}\n${'b'.repeat(20)}\n`, { mode: 0o600 });
    const multiLineRes = runEntrypoint({
      EASYHUBD_BIN: fakeBin,
      EASYHUB_BIND_HOST: '0.0.0.0',
      EASYHUB_AUTH_TOKEN_FILE: multiLineFile,
    });
    assert.notEqual(multiLineRes.status, 0);

    // Directory passed as token file must fail closed
    const dirAsFile = runEntrypoint({
      EASYHUBD_BIN: fakeBin,
      EASYHUB_BIND_HOST: '0.0.0.0',
      EASYHUB_AUTH_TOKEN_FILE: tmp,
    });
    assert.notEqual(dirAsFile.status, 0);
  } finally {
    fs.rmSync(tmp, { recursive: true, force: true });
  }
});

test('docker entrypoint allows non-loopback bind with valid 32+ char token or token file', { skip: process.platform === 'win32' }, () => {
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'easyhub-docker-test-'));
  try {
    const fakeBin = makeFakeEasyhubd(tmp);
    const validToken = '0123456789abcdef0123456789abcdef';

    const direct = runEntrypoint(
      {
        EASYHUBD_BIN: fakeBin,
        EASYHUB_BIND_HOST: '0.0.0.0',
        EASYHUB_AUTH_TOKEN: validToken,
      },
      ['serve']
    );
    assert.equal(direct.status, 0, direct.stderr);
    assert.match(direct.stdout, /ARGS=serve\|BIND=0\.0\.0\.0\|TOKEN_LEN=32/);

    const tokenFile = path.join(tmp, 'token.secret');
    fs.writeFileSync(tokenFile, `${validToken}extra\n`, { mode: 0o600 });
    const viaFile = runEntrypoint({
      EASYHUBD_BIN: fakeBin,
      EASYHUB_BIND_HOST: '::',
      EASYHUB_AUTH_TOKEN_FILE: tokenFile,
    });
    assert.equal(viaFile.status, 0, viaFile.stderr);
    assert.match(viaFile.stdout, /ARGS=serve\|BIND=::\|TOKEN_LEN=37/);

    const unreadable = runEntrypoint({
      EASYHUBD_BIN: fakeBin,
      EASYHUB_BIND_HOST: '0.0.0.0',
      EASYHUB_AUTH_TOKEN_FILE: path.join(tmp, 'missing.secret'),
    });
    assert.notEqual(unreadable.status, 0);
  } finally {
    fs.rmSync(tmp, { recursive: true, force: true });
  }
});

test('Dockerfile and docker-compose.example.yml enforce non-root, healthcheck, and loopback-first defaults', () => {
  const dockerfile = fs.readFileSync(dockerfilePath, 'utf8');
  assert.match(dockerfile, /^USER\s+10001:10001$/m, 'Dockerfile runs as non-root user');
  assert.match(dockerfile, /^HEALTHCHECK\s+/m, 'Dockerfile defines HEALTHCHECK');
  assert.match(dockerfile, /EASYHUB_BIND_HOST=127\.0\.0\.1/, 'Dockerfile defaults to loopback bind');
  assert.match(dockerfile, /EASYHUB_RUNTIME_ROOT=\/var\/lib\/easyhub\/runtime/, 'Dockerfile sets EASYHUB_RUNTIME_ROOT');
  assert.match(dockerfile, /EASYHUB_HOME=\/var\/lib\/easyhub\/data/, 'Dockerfile sets EASYHUB_HOME');
  assert.doesNotMatch(dockerfile, /:latest\b/, 'Dockerfile pins base image tags');

  const compose = fs.readFileSync(composePath, 'utf8');
  assert.match(compose, /read_only:\s*true/, 'compose sets read_only filesystem');
  assert.match(compose, /no-new-privileges:true/, 'compose drops privilege escalation');
  assert.match(compose, /cap_drop:\s*\n\s*-\s*ALL/, 'compose drops all Linux capabilities');
  assert.match(compose, /127\.0\.0\.1:\$\{EASYHUB_PORT:-8787\}:8787/, 'compose binds host port to loopback by default');
  assert.match(compose, /EASYHUB_RUNTIME_ROOT:\s*\/var\/lib\/easyhub\/runtime/, 'compose sets EASYHUB_RUNTIME_ROOT');
  assert.match(compose, /EASYHUB_HOME:\s*\/var\/lib\/easyhub\/data/, 'compose sets EASYHUB_HOME');
  assert.match(compose, /healthcheck:/, 'compose includes healthcheck');
});

function walkCrateRustFiles(dir, out = []) {
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    if (entry.name === 'target' || entry.name === 'vendor' || entry.name === 'node_modules' || entry.name === 'tests') {
      continue;
    }
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) {
      walkCrateRustFiles(full, out);
    } else if (entry.name.endsWith('.rs') && entry.name !== 'tests.rs' && !entry.name.endsWith('_tests.rs')) {
      out.push(full);
    }
  }
  return out;
}

function findCrateRoot(filePath) {
  let dir = path.dirname(filePath);
  while (dir.startsWith(root)) {
    if (fs.existsSync(path.join(dir, 'Cargo.toml'))) return dir;
    dir = path.dirname(dir);
  }
  return null;
}

function stripCfgTestItems(source) {
  let out = '';
  let i = 0;
  while (i < source.length) {
    const idx = source.indexOf('#[cfg(test)]', i);
    if (idx === -1) {
      out += source.slice(i);
      break;
    }
    out += source.slice(i, idx);
    let cursor = idx + '#[cfg(test)]'.length;
    let depth = 0;
    let seenBrace = false;
    while (cursor < source.length) {
      const ch = source[cursor];
      const next = source[cursor + 1];
      if (ch === '/' && next === '/') {
        const nl = source.indexOf('\n', cursor + 2);
        cursor = nl === -1 ? source.length : nl + 1;
        continue;
      }
      if (ch === '/' && next === '*') {
        const end = source.indexOf('*/', cursor + 2);
        cursor = end === -1 ? source.length : end + 2;
        continue;
      }
      if (ch === 'r' && (next === '"' || next === '#')) {
        let hashes = 0;
        let p = cursor + 1;
        while (source[p] === '#') {
          hashes += 1;
          p += 1;
        }
        if (source[p] === '"') {
          const closing = '"' + '#'.repeat(hashes);
          const end = source.indexOf(closing, p + 1);
          cursor = end === -1 ? source.length : end + closing.length;
          continue;
        }
      }
      if (ch === "'" && cursor + 2 < source.length) {
        if (source[cursor + 1] === '\\' && source[cursor + 3] === "'") {
          cursor += 4;
          continue;
        }
        if (source[cursor + 2] === "'") {
          cursor += 3;
          continue;
        }
      }
      if (ch === '"') {
        cursor += 1;
        while (cursor < source.length) {
          if (source[cursor] === '\\') {
            cursor += 2;
            continue;
          }
          if (source[cursor] === '"') {
            cursor += 1;
            break;
          }
          cursor += 1;
        }
        continue;
      }
      if (!seenBrace && ch === ';') {
        cursor += 1;
        break;
      }
      if (ch === '{') {
        seenBrace = true;
        depth += 1;
      } else if (ch === '}' && seenBrace) {
        depth -= 1;
        if (depth === 0) {
          cursor += 1;
          break;
        }
      }
      cursor += 1;
    }
    i = cursor;
  }
  return out;
}

function collectExternalRustIncludes() {
  const cratesDir = path.join(root, 'native', 'core', 'crates');
  const assets = new Map();
  const literalRe = /\binclude_(?:str|bytes)!\s*\(\s*"([^"]+)"\s*\)/g;
  const manifestRe =
    /\binclude_(?:str|bytes)!\s*\(\s*concat!\s*\(\s*env!\s*\(\s*"CARGO_MANIFEST_DIR"\s*\)\s*,\s*"([^"]+)"\s*\)\s*\)/g;

  for (const filePath of walkCrateRustFiles(cratesDir)) {
    const crateRoot = findCrateRoot(filePath);
    if (!crateRoot) continue;
    const prodSource = stripCfgTestItems(fs.readFileSync(filePath, 'utf8'));
    const relFile = path.relative(root, filePath).replaceAll(path.sep, '/');

    for (const match of prodSource.matchAll(literalRe)) {
      const resolved = path.resolve(path.dirname(filePath), match[1]);
      const relAsset = path.relative(root, resolved).replaceAll(path.sep, '/');
      if (!relAsset.startsWith('native/') && relAsset !== 'native') {
        assets.set(relAsset, relFile);
      }
    }
    for (const match of prodSource.matchAll(manifestRe)) {
      const resolved = path.resolve(crateRoot, match[1].replace(/^\/+/, ''));
      const relAsset = path.relative(root, resolved).replaceAll(path.sep, '/');
      if (!relAsset.startsWith('native/') && relAsset !== 'native') {
        assets.set(relAsset, relFile);
      }
    }
  }
  return assets;
}

function parseBuilderCopySources(dockerfile) {
  const lines = dockerfile.split(/\r?\n/);
  let inBuilder = false;
  const sources = [];
  for (const rawLine of lines) {
    const line = rawLine.trim();
    if (!line || line.startsWith('#')) continue;
    if (/^FROM\s+/i.test(line)) {
      inBuilder = /\bAS\s+builder\b/i.test(line);
      continue;
    }
    if (!inBuilder || !/^COPY\s+/i.test(line)) continue;
    const tokens = line
      .slice(4)
      .trim()
      .split(/\s+/)
      .filter((tok) => !tok.startsWith('--'));
    // Last token is destination; preceding tokens are build-context sources.
    for (const src of tokens.slice(0, -1)) {
      sources.push(src.replace(/^\.\//, '').replace(/\/+$/, ''));
    }
  }
  return sources;
}

test('Dockerfile builder stage copies every external compile-time include_str!/include_bytes! asset', () => {
  const dockerfile = fs.readFileSync(dockerfilePath, 'utf8');
  const copySources = parseBuilderCopySources(dockerfile);
  const externalAssets = collectExternalRustIncludes();

  assert.ok(
    externalAssets.size >= 8,
    `Expected at least 8 external compile-time Rust assets, found ${externalAssets.size}`
  );
  assert.ok(
    externalAssets.has('apps/desktop/src/shared/native-ui-catalogs.json'),
    'Scanner must detect concat!(env!("CARGO_MANIFEST_DIR"), ...) external assets'
  );
  assert.ok(
    externalAssets.has('src/defaults/agents.json'),
    'Scanner must detect relative include_str! external assets'
  );

  for (const [assetPath, sourceFile] of externalAssets.entries()) {
    assert.ok(
      fs.existsSync(path.join(root, assetPath)),
      `External Rust include ${assetPath} (from ${sourceFile}) does not exist on disk`
    );
    const covered = copySources.some(
      (copied) => copied === assetPath || assetPath.startsWith(`${copied}/`)
    );
    assert.ok(
      covered,
      `docker/Dockerfile builder stage does not COPY ${assetPath} (required by ${sourceFile})`
    );
  }
});
