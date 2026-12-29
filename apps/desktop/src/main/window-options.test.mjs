import assert from 'node:assert/strict';
import { EventEmitter } from 'node:events';
import test from 'node:test';

import {
  _markMicaWindowForTest,
  DESKTOP_BACKGROUND_COLOR,
  DESKTOP_LIGHT_BACKGROUND_COLOR,
  initialTitleBarWindowOverrides,
  installDesktopWindowMaterial,
  isMicaSupported,
  resolveWindowMaterial,
  setDesktopTitleBarTheme,
  setWindowTitleBarBand,
} from './window-options.ts';

function fakeWindow() {
  const backgrounds = [];
  const overlays = [];
  return {
    backgrounds,
    overlays,
    setBackgroundColor(color) {
      backgrounds.push(color);
    },
    setTitleBarOverlay(overlay) {
      overlays.push(overlay);
    },
  };
}

test('setWindowTitleBarBand updates opaque background colors on non-Mica windows', () => {
  const window = fakeWindow();
  setWindowTitleBarBand(window, true);
  setWindowTitleBarBand(window, false);
  assert.deepEqual(window.backgrounds, [DESKTOP_LIGHT_BACKGROUND_COLOR, DESKTOP_BACKGROUND_COLOR]);
  if (process.platform === 'win32' || process.platform === 'linux') {
    assert.deepEqual(
      window.overlays.map((overlay) => overlay.symbolColor),
      ['black', 'white']
    );
  }
});

test('setWindowTitleBarBand preserves clear Mica background matching setDesktopTitleBarTheme', () => {
  const window = fakeWindow();
  _markMicaWindowForTest(window);

  setDesktopTitleBarTheme(window, 'light');
  setWindowTitleBarBand(window, true);
  setWindowTitleBarBand(window, false);

  assert.deepEqual(window.backgrounds, ['#00000000', '#00000000', '#00000000']);
  if (process.platform === 'win32' || process.platform === 'linux') {
    assert.deepEqual(
      window.overlays.map((overlay) => overlay.symbolColor),
      ['black', 'black', 'white']
    );
  }
});

test('non-Mica platforms (Windows 10, macOS, Linux) resolve standard material without transparent frame overrides', () => {
  assert.equal(isMicaSupported('win32', '10.0.19045'), false);
  assert.equal(isMicaSupported('win32', '10.0.22000'), false);
  assert.equal(isMicaSupported('win32', '10.0.22621'), true);
  assert.equal(isMicaSupported('darwin', '24.0.0'), false);
  assert.equal(isMicaSupported('linux', '6.8.0'), false);

  assert.equal(resolveWindowMaterial({ platform: 'win32', osRelease: '10.0.19045' }), 'standard');
  assert.equal(resolveWindowMaterial({ platform: 'darwin', osRelease: '24.0.0' }), 'standard');
  assert.equal(resolveWindowMaterial({ platform: 'linux', osRelease: '6.8.0' }), 'standard');
  assert.equal(
    resolveWindowMaterial({ platform: 'win32', osRelease: '10.0.22621', nativeAvailable: false }),
    'standard'
  );
  assert.equal(resolveWindowMaterial({ platform: 'win32', osRelease: '10.0.22621', nativeAvailable: true }), 'mica');

  // Windows 10, macOS, and Linux never request backgroundMaterial:'mica' or clear '#00000000' frame.
  for (const env of [
    { platform: 'win32', osRelease: '10.0.19045' },
    { platform: 'darwin', osRelease: '24.0.0' },
    { platform: 'linux', osRelease: '6.8.0' },
  ]) {
    const overrides = initialTitleBarWindowOverrides(env);
    assert.equal(overrides.backgroundMaterial, undefined);
    assert.notEqual(overrides.backgroundColor, '#00000000');
  }

  const win11Overrides = initialTitleBarWindowOverrides({ platform: 'win32', osRelease: '10.0.22621' });
  assert.equal(win11Overrides.backgroundMaterial, 'mica');
  assert.equal(win11Overrides.backgroundColor, '#00000000');
});

test('installDesktopWindowMaterial stamps data-window-material="standard" on non-Mica hosts so skins render cleanly', () => {
  if (isMicaSupported()) return;
  const webContents = new EventEmitter();
  const scripts = [];
  webContents.executeJavaScript = async (code) => {
    scripts.push(code);
  };
  const win = Object.assign(new EventEmitter(), {
    isDestroyed: () => false,
    setTitleBarOverlay: () => {},
    setBackgroundColor: () => {},
    webContents,
  });

  const material = installDesktopWindowMaterial(win, () => {});
  assert.equal(material, 'standard');
  webContents.emit('dom-ready');
  assert.deepEqual(scripts, ["document.documentElement.dataset.windowMaterial = 'standard'"]);
});
