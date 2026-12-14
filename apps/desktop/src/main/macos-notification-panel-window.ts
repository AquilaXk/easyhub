// Real Electron BrowserWindow factory for the unsigned macOS floating notification panel.
// Kept separate from `macos-notification-panel.ts` so the panel manager stays free of runtime Electron imports.
import { BrowserWindow, nativeTheme, screen } from 'electron';
import { builtPreloadPath } from './browser/preload-path';
import {
  createMacNotificationPanelManager,
  type MacNotificationPanelManager,
  type MacNotificationPanelWindow,
} from './macos-notification-panel';
import { tagRendererSurface } from './process-memory-diagnostics';

export function createElectronMacNotificationPanel(options: {
  translate?: (key: string) => string;
}): MacNotificationPanelManager {
  return createMacNotificationPanelManager({
    translate: options.translate,
    getDisplayWorkArea: () => {
      const point = screen.getCursorScreenPoint();
      return screen.getDisplayNearestPoint(point).workArea;
    },
    getTheme: () => (nativeTheme.shouldUseDarkColors ? 'dark' : 'light'),
    onThemeChanged: (listener) => {
      nativeTheme.on('updated', listener);
      return () => nativeTheme.removeListener('updated', listener);
    },
    createWindow: (bounds) => {
      const win = new BrowserWindow({
        ...bounds,
        type: 'panel',
        show: false,
        frame: false,
        transparent: true,
        backgroundColor: '#00000000',
        hasShadow: false,
        resizable: false,
        movable: false,
        minimizable: false,
        maximizable: false,
        fullscreenable: false,
        skipTaskbar: true,
        focusable: false,
        alwaysOnTop: true,
        title: 'EasyHub notifications',
        webPreferences: {
          preload: builtPreloadPath('macos-notification-panel.js'),
          contextIsolation: true,
          sandbox: true,
          nodeIntegration: false,
          devTools: false,
          spellcheck: false,
          backgroundThrottling: false,
        },
      });
      tagRendererSurface(win, 'macos-notification-panel');
      win.webContents.setWindowOpenHandler(() => ({ action: 'deny' }));
      win.webContents.on('will-navigate', (event) => event.preventDefault());
      return win as unknown as MacNotificationPanelWindow;
    },
  });
}
