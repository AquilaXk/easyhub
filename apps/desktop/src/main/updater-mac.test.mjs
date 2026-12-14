import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { mkdtemp, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';
import {
  isAllowedReleaseDownloadUrl,
  isValidSha512Base64,
  macReleaseDownloadUrl,
  MAX_LATEST_MAC_YML_BYTES,
  MAX_LATEST_MAC_YML_FILES,
  parseLatestMacYml,
  resolveMacUpdaterArch,
  verifyFileSha512,
  verifyMacUpdateInfoForArch,
} from './updater-mac.ts';

const VALID_SHA512_ARM64 = createHash('sha512').update('arm64-archive').digest('base64');
const VALID_SHA512_X64 = createHash('sha512').update('x64-archive').digest('base64');

test('resolveMacUpdaterArch pins arm64 under Rosetta translation and returns null off macOS', () => {
  assert.equal(resolveMacUpdaterArch({ platform: 'win32', arch: 'x64', runningUnderARM64Translation: true }), null);
  assert.equal(resolveMacUpdaterArch({ platform: 'linux', arch: 'arm64', runningUnderARM64Translation: false }), null);
  assert.equal(resolveMacUpdaterArch({ platform: 'darwin', arch: 'arm64', runningUnderARM64Translation: false }), 'arm64');
  assert.equal(resolveMacUpdaterArch({ platform: 'darwin', arch: 'x64', runningUnderARM64Translation: true }), 'arm64');
  assert.equal(resolveMacUpdaterArch({ platform: 'darwin', arch: 'x64', runningUnderARM64Translation: false }), 'x64');
});

test('parseLatestMacYml parses multi-arch files and fails closed on oversized or malformed manifests', () => {
  const manifest = parseLatestMacYml(`
version: 0.2.0
files:
  - url: easyhub-desktop-mac-x64.zip
    sha512: ${VALID_SHA512_X64}
    size: 100
  - url: easyhub-desktop-mac-arm64.zip
    sha512: ${VALID_SHA512_ARM64}
    size: 102
path: easyhub-desktop-mac-x64.zip
sha512: ${VALID_SHA512_X64}
`);
  assert.equal(manifest.version, '0.2.0');
  assert.equal(manifest.files.length, 2);
  assert.equal(manifest.files[1].url, 'easyhub-desktop-mac-arm64.zip');
  assert.equal(manifest.files[1].sha512, VALID_SHA512_ARM64);

  // Standard YAML also allows zero-indented block sequence items directly under `files:`.
  const zeroIndent = parseLatestMacYml(`
version: 0.2.1
files:
- url: easyhub-desktop-mac-arm64.zip
  sha512: ${VALID_SHA512_ARM64}
  size: 102
`);
  assert.equal(zeroIndent.version, '0.2.1');
  assert.equal(zeroIndent.files.length, 1);
  assert.equal(zeroIndent.files[0].url, 'easyhub-desktop-mac-arm64.zip');
  assert.equal(zeroIndent.files[0].sha512, VALID_SHA512_ARM64);

  assert.throws(() => parseLatestMacYml('files:\n  - url: a.zip\n'), /missing a version/i);
  assert.throws(() => parseLatestMacYml(`version: 1.0.0\n#${'a'.repeat(MAX_LATEST_MAC_YML_BYTES)}`), /maximum allowed size/i);

  const tooManyFiles = [
    'version: 1.0.0',
    'files:',
    ...Array.from({ length: MAX_LATEST_MAC_YML_FILES + 1 }, (_, i) => `  - url: f${i}.zip\n    sha512: ${VALID_SHA512_ARM64}`),
  ].join('\n');
  assert.throws(() => parseLatestMacYml(tooManyFiles), /maximum allowed file entries/i);
});

test('verifyMacUpdateInfoForArch enforces arm64 pinning and valid per-arch sha512', () => {
  const dualArch = parseLatestMacYml(`
version: 0.2.0
files:
  - url: easyhub-desktop-mac-x64.zip
    sha512: ${VALID_SHA512_X64}
  - url: easyhub-desktop-mac-arm64.zip
    sha512: ${VALID_SHA512_ARM64}
`);

  assert.deepEqual(verifyMacUpdateInfoForArch(dualArch, 'arm64'), {
    arch: 'arm64',
    url: 'easyhub-desktop-mac-arm64.zip',
    sha512: VALID_SHA512_ARM64,
  });
  assert.deepEqual(verifyMacUpdateInfoForArch(dualArch, 'x64'), {
    arch: 'x64',
    url: 'easyhub-desktop-mac-x64.zip',
    sha512: VALID_SHA512_X64,
  });

  // Strict ARM64 pin: refuse silent downgrade to x64 when arm64 zip is absent.
  const x64Only = {
    version: '0.2.0',
    files: [{ url: 'easyhub-desktop-mac-x64.zip', sha512: VALID_SHA512_X64 }],
  };
  assert.throws(() => verifyMacUpdateInfoForArch(x64Only, 'arm64'), /No arm64 macOS update archive/i);

  // Exact architecture entry takes precedence over universal even when universal is listed first.
  const VALID_SHA512_UNIVERSAL = createHash('sha512').update('universal-archive').digest('base64');
  const universalFirst = {
    version: '0.2.0',
    files: [
      { url: 'easyhub-desktop-mac-universal.zip', sha512: VALID_SHA512_UNIVERSAL },
      { url: 'easyhub-desktop-mac-arm64.zip', sha512: VALID_SHA512_ARM64 },
      { url: 'easyhub-desktop-mac-x64.zip', sha512: VALID_SHA512_X64 },
    ],
  };
  assert.deepEqual(verifyMacUpdateInfoForArch(universalFirst, 'arm64'), {
    arch: 'arm64',
    url: 'easyhub-desktop-mac-arm64.zip',
    sha512: VALID_SHA512_ARM64,
  });
  assert.deepEqual(verifyMacUpdateInfoForArch(universalFirst, 'x64'), {
    arch: 'x64',
    url: 'easyhub-desktop-mac-x64.zip',
    sha512: VALID_SHA512_X64,
  });

  // Reject missing or truncated/invalid sha512 checksums fail-closed.
  const badSha = {
    version: '0.2.0',
    files: [{ url: 'easyhub-desktop-mac-arm64.zip', sha512: 'not-a-valid-sha512' }],
  };
  assert.throws(() => verifyMacUpdateInfoForArch(badSha, 'arm64'), /Invalid or missing sha512/i);
  assert.equal(isValidSha512Base64(VALID_SHA512_ARM64), true);
  assert.equal(isValidSha512Base64(Buffer.from('short').toString('base64')), false);
});

test('verifyFileSha512 validates downloaded archive contents in constant time', async () => {
  const dir = await mkdtemp(join(tmpdir(), 'easyhub-updater-sha512-'));
  try {
    const file = join(dir, 'easyhub-desktop-mac-arm64.zip');
    await writeFile(file, 'arm64-archive');
    assert.equal(await verifyFileSha512(file, VALID_SHA512_ARM64), true);
    assert.equal(await verifyFileSha512(file, VALID_SHA512_X64), false);
    assert.equal(await verifyFileSha512(file, 'bad-checksum'), false);
  } finally {
    await rm(dir, { recursive: true, force: true });
  }
});

test('macReleaseDownloadUrl and isAllowedReleaseDownloadUrl restrict opens to verified GitHub releases', () => {
  assert.equal(macReleaseDownloadUrl('0.2.0'), 'https://github.com/AquilaXk/easyhub/releases/tag/v0.2.0');
  assert.equal(macReleaseDownloadUrl('v0.2.1-beta.1'), 'https://github.com/AquilaXk/easyhub/releases/tag/v0.2.1-beta.1');
  assert.equal(macReleaseDownloadUrl('../evil'), 'https://github.com/AquilaXk/easyhub/releases/latest');

  assert.equal(isAllowedReleaseDownloadUrl('https://github.com/AquilaXk/easyhub/releases/tag/v0.2.0'), true);
  assert.equal(isAllowedReleaseDownloadUrl('http://github.com/AquilaXk/easyhub/releases/latest'), false);
  assert.equal(isAllowedReleaseDownloadUrl('https://evil.example/AquilaXk/easyhub/releases/latest'), false);
  assert.equal(isAllowedReleaseDownloadUrl('javascript:alert(1)'), false);
});
