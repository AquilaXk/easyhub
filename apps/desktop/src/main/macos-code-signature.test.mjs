import assert from 'node:assert/strict';
import { test } from 'node:test';
import {
  detectMacCodeSignature,
  inspectMacCodeSignature,
  isUnsignedMacApp,
  primeMacCodeSignature,
  resetMacCodeSignatureCacheForTest,
  resolveMacAppBundlePath,
} from './macos-code-signature.ts';

test('resolveMacAppBundlePath extracts the .app bundle from Contents/MacOS executables', () => {
  assert.equal(resolveMacAppBundlePath('/Applications/EasyHub.app/Contents/MacOS/EasyHub'), '/Applications/EasyHub.app');
  assert.equal(resolveMacAppBundlePath('/usr/local/bin/easyhub'), '/usr/local/bin/easyhub');
  assert.equal(resolveMacAppBundlePath(''), '');
});

test('inspectMacCodeSignature classifies Developer ID, adhoc, unsigned, and malformed outputs fail-closed', () => {
  assert.equal(
    inspectMacCodeSignature(`
Executable=/Applications/EasyHub.app/Contents/MacOS/EasyHub
Identifier=io.easyhub.desktop
Authority=Developer ID Application: Example Corp (TEAM123456)
TeamIdentifier=TEAM123456
`),
    'signed'
  );
  assert.equal(
    inspectMacCodeSignature(`
Executable=/Applications/EasyHub.app/Contents/MacOS/EasyHub
Signature=adhoc
`),
    'adhoc'
  );
  // Ad-hoc takes precedence even if stray Authority lines exist in untrusted output.
  assert.equal(
    inspectMacCodeSignature('Authority=Developer ID Application: Fake\nSignature=adhoc'),
    'adhoc'
  );
  assert.equal(inspectMacCodeSignature('code object is not signed at all'), 'unsigned');
  assert.equal(inspectMacCodeSignature(''), 'unsigned');
  // Oversized untrusted output beyond 64 KiB does not allow trailing forged Authority lines.
  const hugePrefix = 'x'.repeat(70 * 1024);
  assert.equal(inspectMacCodeSignature(`${hugePrefix}\nAuthority=Developer ID Application: Late`), 'unsigned');
});

test('detectMacCodeSignature handles non-macOS, unpackaged dev, signed, adhoc, and failing codesign', async () => {
  assert.equal(
    await detectMacCodeSignature({ platform: 'win32', isPackaged: false, execPath: 'C:\\EasyHub.exe' }),
    'signed'
  );
  assert.equal(
    await detectMacCodeSignature({ platform: 'darwin', isPackaged: false, execPath: '/tmp/Electron' }),
    'unsigned'
  );

  let seenPath = '';
  const signed = await detectMacCodeSignature({
    platform: 'darwin',
    isPackaged: true,
    execPath: '/Applications/EasyHub.app/Contents/MacOS/EasyHub',
    runCodesign: async (bundlePath) => {
      seenPath = bundlePath;
      return { stdout: '', stderr: 'Authority=Developer ID Application: EasyHub\n' };
    },
  });
  assert.equal(seenPath, '/Applications/EasyHub.app');
  assert.equal(signed, 'signed');

  const adhoc = await detectMacCodeSignature({
    platform: 'darwin',
    isPackaged: true,
    execPath: '/Applications/EasyHub.app/Contents/MacOS/EasyHub',
    runCodesign: async () => ({ stdout: '', stderr: 'Signature=adhoc\n' }),
  });
  assert.equal(adhoc, 'adhoc');

  const failed = await detectMacCodeSignature({
    platform: 'darwin',
    isPackaged: true,
    execPath: '/Applications/EasyHub.app/Contents/MacOS/EasyHub',
    runCodesign: async () => {
      throw new Error('codesign failed');
    },
  });
  assert.equal(failed, 'unsigned');
});

test('isUnsignedMacApp fails closed before priming and reflects primed signed status', async () => {
  resetMacCodeSignatureCacheForTest();
  assert.equal(isUnsignedMacApp({ platform: 'linux', isPackaged: true }), false);
  assert.equal(isUnsignedMacApp({ platform: 'darwin', isPackaged: false }), true);
  assert.equal(isUnsignedMacApp({ platform: 'darwin', isPackaged: true }), true);

  await primeMacCodeSignature({
    platform: 'darwin',
    isPackaged: true,
    execPath: '/Applications/EasyHub.app/Contents/MacOS/EasyHub',
    runCodesign: async () => ({ stdout: '', stderr: 'Authority=Developer ID Application: EasyHub' }),
  });
  assert.equal(isUnsignedMacApp({ platform: 'darwin', isPackaged: true }), false);
  resetMacCodeSignatureCacheForTest();
});
