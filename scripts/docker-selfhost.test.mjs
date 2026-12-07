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
        let blockDepth = 1;
        cursor += 2;
        while (cursor < source.length && blockDepth > 0) {
          if (source[cursor] === '/' && source[cursor + 1] === '*') {
            blockDepth += 1;
            cursor += 2;
            continue;
          }
          if (source[cursor] === '*' && source[cursor + 1] === '/') {
            blockDepth -= 1;
            cursor += 2;
            continue;
          }
          cursor += 1;
        }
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
        if (source[cursor + 1] === '\\') {
          const endQuote = source.indexOf("'", cursor + 2);
          if (endQuote !== -1 && endQuote - cursor <= 12) {
            cursor = endQuote + 1;
            continue;
          }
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

function extractBalancedMacroArgs(source, macroRe) {
  const pairs = { '(': ')', '[': ']', '{': '}' };
  const results = [];
  for (const match of source.matchAll(macroRe)) {
    const open = match[1];
    const close = pairs[open];
    let depth = 1;
    let i = match.index + match[0].length;
    while (i < source.length && depth > 0) {
      const ch = source[i];
      if (ch === '"') {
        i += 1;
        while (i < source.length) {
          if (source[i] === '\\') {
            i += 2;
            continue;
          }
          if (source[i] === '"') {
            i += 1;
            break;
          }
          i += 1;
        }
        continue;
      }
      if (ch === open) depth += 1;
      else if (ch === close) depth -= 1;
      i += 1;
    }
    if (depth === 0) {
      results.push(source.slice(match.index + match[0].length, i - 1).trim());
    }
  }
  return results;
}

function collectExternalRustIncludes() {
  const nativeDir = path.join(root, 'native');
  const assets = new Map();
  const includeMacroRe = /\binclude_(?:str|bytes)!\s*([(\[{])/g;

  for (const filePath of walkCrateRustFiles(nativeDir)) {
    const crateRoot = findCrateRoot(filePath);
    if (!crateRoot) continue;
    const prodSource = stripCfgTestItems(fs.readFileSync(filePath, 'utf8'));
    const relFile = path.relative(root, filePath).replaceAll(path.sep, '/');

    for (const arg of extractBalancedMacroArgs(prodSource, includeMacroRe)) {
      if (arg.includes('OUT_DIR')) continue;
      const isManifest = /\benv!\s*\(\s*"CARGO_MANIFEST_DIR"\s*\)/.test(arg);
      const segments = [...arg.matchAll(/"([^"]+)"/g)].map((m) => m[1]);
      const pathParts = isManifest ? segments.filter((s) => s !== 'CARGO_MANIFEST_DIR') : segments;
      if (pathParts.length === 0) continue;
      const joined = pathParts.join('');
      const resolved = isManifest
        ? path.resolve(crateRoot, joined.replace(/^\/+/, ''))
        : path.resolve(path.dirname(filePath), joined);
      const relAsset = path.relative(root, resolved).replaceAll(path.sep, '/');
      if (!relAsset.startsWith('native/') && relAsset !== 'native') {
        assets.set(relAsset, relFile);
      }
    }
  }
  return assets;
}

function joinDockerfileContinuations(dockerfile) {
  const rawLines = dockerfile.split(/\r?\n/);
  const logical = [];
  let buf = '';
  for (const rawLine of rawLines) {
    const trimmed = rawLine.trim();
    if (!buf && (!trimmed || trimmed.startsWith('#'))) continue;
    if (trimmed.endsWith('\\')) {
      buf += `${trimmed.slice(0, -1)} `;
    } else {
      buf += trimmed;
      logical.push(buf.trim());
      buf = '';
    }
  }
  if (buf.trim()) logical.push(buf.trim());
  return logical;
}

function parseBuilderCopyMappings(dockerfile) {
  let inBuilder = false;
  let workdir = '/';
  const mappings = [];

  for (const line of joinDockerfileContinuations(dockerfile)) {
    if (/^FROM\s+/i.test(line)) {
      inBuilder = /\bAS\s+builder\b/i.test(line);
      workdir = '/';
      continue;
    }
    if (!inBuilder) continue;

    if (/^WORKDIR\s+/i.test(line)) {
      const nextDir = line.slice(7).trim();
      workdir = nextDir.startsWith('/') ? path.posix.normalize(nextDir) : path.posix.normalize(path.posix.join(workdir, nextDir));
      continue;
    }
    if (!/^COPY\s+/i.test(line)) continue;

    let rest = line.slice(4).trim();
    let fromStage = false;
    while (rest.startsWith('--')) {
      const spaceIdx = rest.search(/\s/);
      if (spaceIdx === -1) break;
      const flag = rest.slice(0, spaceIdx);
      if (/^--from=/i.test(flag)) fromStage = true;
      rest = rest.slice(spaceIdx).trim();
    }
    if (fromStage) continue;

    let args;
    if (rest.startsWith('[')) {
      args = JSON.parse(rest);
    } else {
      args = rest.split(/\s+/);
    }
    if (!Array.isArray(args) || args.length < 2) continue;

    const rawDest = String(args[args.length - 1]);
    const sources = args.slice(0, -1).map((s) => String(s));
    const destEndsWithSlash = rawDest.endsWith('/') || rawDest === '.' || rawDest === './';
    const baseDest = rawDest.startsWith('/')
      ? path.posix.normalize(rawDest)
      : path.posix.normalize(path.posix.join(workdir, rawDest));

    for (const rawSrc of sources) {
      const normSrc = path.posix.normalize(rawSrc.replace(/^\.\//, '')).replace(/\/+$/, '');
      const isDirSource = fs.existsSync(path.join(root, normSrc)) && fs.statSync(path.join(root, normSrc)).isDirectory();
      const containerDest =
        destEndsWithSlash && !isDirSource
          ? path.posix.join(baseDest, path.posix.basename(normSrc))
          : baseDest;
      mappings.push({ src: normSrc, dest: containerDest, workdir });
    }
  }
  return mappings;
}

function isAssetCoveredByBuilderCopies(mappings, assetPath) {
  return mappings.some(({ src, dest, workdir }) => {
    const expectedDest = path.posix.normalize(path.posix.join(workdir, assetPath));
    if (src === '.') {
      return path.posix.normalize(path.posix.join(dest, assetPath)) === expectedDest;
    }
    if (src === assetPath) {
      return dest === expectedDest;
    }
    if (assetPath.startsWith(`${src}/`)) {
      const subRel = assetPath.slice(src.length + 1);
      return path.posix.normalize(path.posix.join(dest, subRel)) === expectedDest;
    }
    return false;
  });
}

test('Dockerfile builder stage copies every external compile-time include_str!/include_bytes! asset', () => {
  const dockerfile = fs.readFileSync(dockerfilePath, 'utf8');
  const copyMappings = parseBuilderCopyMappings(dockerfile);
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

  // Self-check: parser must reject mismatched destination paths and ignore COPY --from=...
  const badDestMappings = parseBuilderCopyMappings(
    'FROM rust:1.99.1-bookworm AS builder\nWORKDIR /src\nCOPY apps/desktop/src/shared/native-ui-catalogs.json ./\nCOPY --from=other src/defaults/agents.json src/defaults/agents.json\n'
  );
  assert.equal(
    isAssetCoveredByBuilderCopies(badDestMappings, 'apps/desktop/src/shared/native-ui-catalogs.json'),
    false,
    'COPY into ./ drops parent directories and must not be counted as covered'
  );
  assert.equal(
    isAssetCoveredByBuilderCopies(badDestMappings, 'src/defaults/agents.json'),
    false,
    'COPY --from=... does not copy from build context and must not be counted as covered'
  );

  for (const [assetPath, sourceFile] of externalAssets.entries()) {
    assert.ok(
      fs.existsSync(path.join(root, assetPath)),
      `External Rust include ${assetPath} (from ${sourceFile}) does not exist on disk`
    );
    assert.ok(
      isAssetCoveredByBuilderCopies(copyMappings, assetPath),
      `docker/Dockerfile builder stage does not COPY ${assetPath} to /src/${assetPath} (required by ${sourceFile})`
    );
  }
});
