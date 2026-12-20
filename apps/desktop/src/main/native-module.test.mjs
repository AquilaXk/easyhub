import assert from 'node:assert/strict';
import test from 'node:test';

import { cargoLibraryFile, loadNativeModule, loadWindowModule, nativeModulePath } from './native-module.ts';

test('easyhub_window.node is opened once per file and shared; a file that fails to open is tried again at the next call', (t) => {
  const opened = [];
  const dlopen = process.dlopen;
  t.after(() => {
    process.dlopen = dlopen;
  });
  process.dlopen = (module, library) => {
    opened.push(library);
    if (library.includes('missing')) throw new Error(`cannot open ${library}`);
    module.exports = { library };
  };
  const first = loadWindowModule('C:/shared/easyhub_window.node');
  assert.equal(loadWindowModule('C:/shared/easyhub_window.node'), first);
  assert.deepEqual(first, { library: 'C:/shared/easyhub_window.node' });
  assert.notEqual(loadWindowModule('C:/other/easyhub_window.node'), first);
  assert.throws(() => loadWindowModule('C:/missing/easyhub_window.node'), /cannot open/);
  assert.throws(() => loadWindowModule('C:/missing/easyhub_window.node'), /cannot open/);
  assert.deepEqual(opened, [
    'C:/shared/easyhub_window.node',
    'C:/other/easyhub_window.node',
    'C:/missing/easyhub_window.node',
    'C:/missing/easyhub_window.node',
  ]);
});

test('cargo names the library of a crate by the platform', () => {
  assert.equal(cargoLibraryFile('easyhub_main_native', 'win32'), 'easyhub_main_native.dll');
  assert.equal(cargoLibraryFile('easyhub_main_native', 'darwin'), 'libeasyhub_main_native.dylib');
  assert.equal(cargoLibraryFile('easyhub_main_native', 'linux'), 'libeasyhub_main_native.so');
});

test('a module that is not built is a fatal error naming the file, raised at the first call and not before', () => {
  const otherSpec = {
    crate: 'easyhub-no-such-crate',
    packagedFile: 'easyhub_no_such.node',
    builtFile: (platform) => cargoLibraryFile('easyhub_no_such', platform),
    check() {},
  };
  assert.match(nativeModulePath(otherSpec), /easyhub_no_such/);
  assert.throws(
    () => loadNativeModule(otherSpec),
    (error) => {
      assert.match(
        error.message,
        /easyhub_no_such\.node could not be loaded from .*easyhub_no_such.*cargo build --locked --release in native\/easyhub-no-such-crate/
      );
      assert.doesNotMatch(error.message, /build-test-native\.mjs/);
      return true;
    }
  );

  const mainNativeSpec = {
    crate: 'easyhub-main-native',
    packagedFile: 'easyhub_main_native.node',
    builtFile: (platform) => cargoLibraryFile('easyhub_no_such_main_native', platform),
    check() {},
  };
  assert.throws(
    () => loadNativeModule(mainNativeSpec),
    /easyhub_main_native\.node could not be loaded from .*build-test-native\.mjs.*cargo build --locked --release in native\/easyhub-main-native/
  );
});
