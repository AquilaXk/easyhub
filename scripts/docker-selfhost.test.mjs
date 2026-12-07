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
