import { createHash } from 'node:crypto';
import { existsSync } from 'node:fs';
import { join } from 'node:path';
import { pathToFileURL } from 'node:url';
import { app, type BrowserWindow, dialog, ipcMain } from 'electron';
import { DESKTOP_IPC } from '../../shared/contract';
import { RENDERER_CACHE_NAMES } from '../../shared/renderer-cache';
import type { ConnectionIdentity, WindowRouteRegistry } from '../connections';
import type { DesktopDiagnostics } from '../desktop-diagnostics';
import { displayExitCode } from '../desktop-service-client';
import { createRendererCache, type RendererCaches } from '../ipc-renderer-cache';
import { nativeT, refreshNativeUiLanguage } from '../native-i18n';
import { createPaneLayoutFile, PANE_LAYOUT_FILE } from '../pane-layout-file';
import { desktopPermissionAllowed } from '../permission-policy';
import { rendererRecoveryDecision } from '../renderer-recovery';

const DESKTOP_WINDOW_SHOW_DEADLINE_MS = 3_000;

export function configuredDevelopmentUrl(candidate: string): URL {
  try {
    const url = new URL(candidate);
    const localHost = url.hostname === '127.0.0.1' || url.hostname === 'localhost';
    if (!localHost || (url.protocol !== 'http:' && url.protocol !== 'https:')) {
      throw new Error('Development renderer URL must use a local HTTP(S) origin.');
    }
    return url;
  } catch {
    throw new Error('Invalid local development renderer URL.');
  }
}

/** Where the renderer is loaded from, what it may navigate to, and the icon the
 *  taskbar button carries. */
export function resolveRendererTarget(mainDir: string): {
  developmentUrl: string | undefined;
  packagedRendererPath: string;
  rendererUrl: URL;
  brandIconPath: string | null;
  isAllowedNavigation: (candidate: string) => boolean;
} {
  const developmentUrl = process.env.ELECTRON_RENDERER_URL;
  const packagedRendererPath = join(mainDir, '../renderer/index.html');
  // Use an explicit runtime icon even in packaged builds. Relying only on the
  // executable's embedded resource leaves the live taskbar button at the mercy
  // of Explorer's stale icon cache after an in-place installer upgrade.
  const brandIconPath =
    [
      ...(app.isPackaged ? [join(process.resourcesPath, 'easyhub.ico')] : []),
      ...['easyhub.ico', 'easyhub.png'].map((name) => join(app.getAppPath(), 'build', name)),
    ].find((candidate) => existsSync(candidate)) ?? null;
  const rendererUrl = developmentUrl
    ? configuredDevelopmentUrl(developmentUrl)
    : new URL(pathToFileURL(packagedRendererPath).href);
  return {
    developmentUrl,
    packagedRendererPath,
    rendererUrl,
    brandIconPath,
    isAllowedNavigation: (candidate: string): boolean => {
      try {
        const target = new URL(candidate);
        return developmentUrl ? target.origin === rendererUrl.origin : target.href === rendererUrl.href;
      } catch {
        return false;
      }
    },
  };
}

/** Per-connection storage name: ids are user data, file and partition names
 *  are not. */
export function connectionStorageKey(connection: ConnectionIdentity): string {
  return createHash('sha256').update(connection.id).digest('hex').slice(0, 16);
}

export function connectionWindowStatePath(connection: ConnectionIdentity): string {
  return join(
    app.getPath('userData'),
    connection.kind === 'local' ? 'window-state.json' : `window-state-ssh-${connectionStorageKey(connection)}.json`
  );
}

/** The profile-file copy of the window's pane layout, beside its window state
 *  and named the same way: a server window's layout is its own. */
export function connectionPaneLayoutFile(
  connection: ConnectionIdentity,
  onFailure: (stage: 'read' | 'write', error: unknown) => void
) {
  return createPaneLayoutFile(
    join(
      app.getPath('userData'),
      connection.kind === 'local' ? PANE_LAYOUT_FILE : `pane-layout-ssh-${connectionStorageKey(connection)}.json`
    ),
    onFailure
  );
}

/** The window's large caches (ipc-renderer-cache.ts), their files named like its pane layout file: a server window's
 *  are its own. */
export function connectionRendererCaches(
  connection: ConnectionIdentity,
  profileFileFailure: (
    event: string,
    details?: Record<string, string>
  ) => (stage: 'read' | 'write', error: unknown) => void
): RendererCaches {
  const owner = connection.kind === 'local' ? '' : `-ssh-${connectionStorageKey(connection)}`;
  const cache = (name: string) =>
    createRendererCache(
      join(app.getPath('userData'), `renderer-cache-${name}${owner}.json`),
      profileFileFailure('renderer-cache-file-failed', { cache: name })
    );
  return Object.fromEntries(RENDERER_CACHE_NAMES.map((name) => [name, cache(name)])) as RendererCaches;
}

/** A server window keeps its renderer storage (open session, drafts, panes)
 *  in its own persistent partition: those ids belong to the server's daemon
 *  and must never be read back by this PC's window, or the other way round. */
export function connectionPartition(connection: ConnectionIdentity): string | undefined {
  return connection.kind === 'local' ? undefined : `persist:easyhub-ssh-${connectionStorageKey(connection)}`;
}

export function createRendererSessionPolicyInstaller(options: {
  windowRoutes: WindowRouteRegistry;
  buildCspHeader: (development: boolean) => string;
  getDiagnostics: () => DesktopDiagnostics | null;
}) {
  const policedRendererSessions = new WeakSet<Electron.Session>();

  /** The app renderer's CSP and permissions, for this PC's session and for each
   *  server window's partition. */
  return function installRendererSessionPolicy(target: Electron.Session): void {
    if (policedRendererSessions.has(target)) return;
    policedRendererSessions.add(target);
    target.webRequest.onHeadersReceived((details, callback) => {
      // Other responses keep their headers: stamped onto a previewed PDF and Chromium's PDF viewer page,
      // `frame-ancestors 'none'` blanks the editor's PDF preview.
      const rendererOrigin = process.env.ELECTRON_RENDERER_URL;
      if (!details.url.startsWith('file:') && !(rendererOrigin && details.url.startsWith(rendererOrigin))) {
        callback({});
        return;
      }
      const development = Boolean(process.env.ELECTRON_RENDERER_URL);
      callback({
        responseHeaders: {
          ...details.responseHeaders,
          'Content-Security-Policy': [options.buildCspHeader(development)],
        },
      });
    });
    const trustedPermissionSender = (webContents: Electron.WebContents | null) =>
      webContents && !webContents.isDestroyed() && options.windowRoutes.has(webContents.id) ? webContents : null;
    target.setPermissionCheckHandler((webContents, permission) =>
      desktopPermissionAllowed(permission, webContents, trustedPermissionSender(webContents))
    );
    target.setPermissionRequestHandler((webContents, permission, callback) => {
      const allowed = desktopPermissionAllowed(permission, webContents, trustedPermissionSender(webContents));
      if (!allowed) {
        options.getDiagnostics()?.write('permission-request', { permission });
      }
      callback(allowed);
    });
  };
}

export function installRendererCrashRecovery(options: {
  window: BrowserWindow;
  reloadRenderer: () => void;
  followsStorageLoss: () => boolean;
  /** Whether this end is the one the user asked for to reload a hung interface, asked once: it is no failure to count. */
  followsReloadRequest: () => boolean;
  isQuitting: () => boolean;
  getDiagnostics: () => DesktopDiagnostics | null;
  getProcessMemory: () => Record<string, unknown>;
  getSystemMemory: () => Record<string, unknown>;
  getCrashReporterStatus: () => string;
}): void {
  const { window, reloadRenderer, followsStorageLoss, followsReloadRequest } = options;
  let rendererFailureTimes: number[] = [];
  let rendererRecoveryPromptOpen = false;
  window.webContents.on('render-process-gone', (_event, details) => {
    const requested = followsReloadRequest();
    if (followsStorageLoss() || requested) {
      reloadRenderer();
      return;
    }
    const recovery = rendererRecoveryDecision(rendererFailureTimes, details.reason);
    rendererFailureTimes = recovery.failures;
    options.getDiagnostics()?.write('render-process-gone', {
      reason: details.reason,
      exitCode: details.exitCode,
      exitText: displayExitCode(details.exitCode),
      recovery: recovery.action,
      ...options.getProcessMemory(),
      systemMemory: options.getSystemMemory(),
      crashReporterStatus: options.getCrashReporterStatus(),
    });
    if (recovery.action === 'reload') {
      setTimeout(reloadRenderer, 250);
      return;
    }
    if (recovery.action !== 'prompt' || rendererRecoveryPromptOpen || options.isQuitting() || window.isDestroyed())
      return;
    rendererRecoveryPromptOpen = true;
    void dialog
      .showMessageBox(window, {
        type: 'error',
        title: nativeT('EasyHub needs to recover'),
        message: nativeT('The interface stopped repeatedly.'),
        detail: nativeT('Your active task remains in the desktop host. Reload the interface to continue.'),
        buttons: [nativeT('Reload interface'), nativeT('Close window')],
        defaultId: 0,
        cancelId: 1,
        noLink: true,
      })
      .then(({ response }) => {
        if (response === 0) reloadRenderer();
        else if (!window.isDestroyed()) window.close();
      })
      .catch(() => reloadRenderer())
      .finally(() => {
        rendererRecoveryPromptOpen = false;
      });
  });
}

/** A window whose renderer stopped answering says so: the user reloads the interface or keeps waiting, and the prompt goes
 *  when the renderer answers again or a quit begins. */
export function installRendererHangPrompt(options: {
  window: BrowserWindow;
  reloadInterface: () => void;
  isQuitting: () => boolean;
  getDiagnostics: () => DesktopDiagnostics | null;
}): void {
  const { window, reloadInterface } = options;
  let open: AbortController | null = null;
  window.on('unresponsive', () => {
    // A renderer paused in the developer tools is not hung.
    if (open || options.isQuitting() || window.isDestroyed() || window.webContents.isDevToolsOpened()) {
      return;
    }
    const prompt = new AbortController();
    open = prompt;
    void dialog
      .showMessageBox(window, {
        type: 'warning',
        title: nativeT('EasyHub needs to recover'),
        message: nativeT('EasyHub needs to recover'),
        detail: nativeT('Your active task remains in the desktop host. Reload the interface to continue.'),
        buttons: [nativeT('Reload interface'), nativeT('Cancel')],
        defaultId: 0,
        cancelId: 1,
        noLink: true,
        signal: prompt.signal,
      })
      .then(({ response }) => {
        if (response !== 0 || prompt.signal.aborted) return;
        options.getDiagnostics()?.write('renderer-unresponsive-reload');
        reloadInterface();
      })
      .catch(() => {})
      .finally(() => {
        if (open === prompt) open = null;
      });
  });
  const dismiss = () => open?.abort();
  window.on('responsive', dismiss);
  app.on('before-quit', dismiss);
  window.on('closed', () => {
    dismiss();
    app.off('before-quit', dismiss);
  });
}

/** The renderer stays on the document it was opened with, and opens no others. */
export function installNavigationGuards(
  window: BrowserWindow,
  isAllowedNavigation: (candidate: string) => boolean
): void {
  window.webContents.setWindowOpenHandler(() => ({ action: 'deny' }));
  window.webContents.on('will-navigate', (event, url) => {
    if (!isAllowedNavigation(url)) event.preventDefault();
  });
  window.webContents.on('will-redirect', (event, url) => {
    if (!isAllowedNavigation(url)) event.preventDefault();
  });
}

/** Pins only the application shell; Browser Use guests keep their own zoom. */
export function pinShellZoom(window: BrowserWindow): void {
  window.webContents.setZoomFactor(1);
  void window.webContents.setVisualZoomLevelLimits(1, 1);
  window.webContents.on('dom-ready', () => {
    window.webContents.setZoomFactor(1);
  });
}

/** A hidden Chromium surface can throttle requestAnimationFrame and delay ready-to-show for seconds; the renderer's
  layout-commit handshake plus did-finish-load is sufficient, ready-to-show is used when it arrives first, and an absolute
  deadline shows the window either way. */
export function createWindowPresentation(options: {
  window: BrowserWindow;
  startupStartedAt: number;
  desktopWindowHeldHidden: boolean;
  getDiagnostics: () => DesktopDiagnostics | null;
  afterRendererReady: () => void;
}) {
  const { window, startupStartedAt, desktopWindowHeldHidden, getDiagnostics, afterRendererReady } = options;
  let readyToShow = false;
  let rendererCommitted = false;
  let rendererLoaded = false;
  let shown = false;
  let showDeadline: NodeJS.Timeout | null = null;
  let visibleFrameAnnounced = false;
  const announceVisibleFrame = () => {
    if (window.isDestroyed() || window.webContents.isDestroyed()) return;
    visibleFrameAnnounced = true;
    void window.webContents
      .executeJavaScript(`new Promise((resolve) => {
      requestAnimationFrame(() => requestAnimationFrame(() => {
        window.__easyhubWindowShown = true;
        window.dispatchEvent(new Event("easyhub:window-shown"));
        resolve(true);
      }));
    })`)
      .then(() => {
        getDiagnostics()?.write('window-visible-frame', {
          totalMs: Date.now() - startupStartedAt,
        });
      })
      .catch(() => {});
  };
  window.webContents.on('did-finish-load', () => {
    if (!visibleFrameAnnounced || window.isDestroyed() || window.webContents.isDestroyed() || !window.isVisible())
      return;
    announceVisibleFrame();
  });
  const showWhenComposed = (force = false, reason = 'composed') => {
    if (shown || window.isDestroyed()) return;
    if (!force && !(rendererCommitted && (readyToShow || rendererLoaded))) return;
    shown = true;
    if (showDeadline) clearTimeout(showDeadline);
    showDeadline = null;
    if (desktopWindowHeldHidden) {
      getDiagnostics()?.write('window-held-hidden', {
        durationMs: Date.now() - startupStartedAt,
        forced: force,
        reason,
      });
      return;
    }
    window.show();
    getDiagnostics()?.write('window-shown', {
      durationMs: Date.now() - startupStartedAt,
      forced: force,
      reason,
    });
    // Renderer prewarms wait until the window has produced two VISIBLE
    // composed frames. Hidden-window chunk evaluation caused the first shown
    // frame itself to hitch even though the DOM was already committed.
    if (window.webContents.isLoadingMainFrame()) {
      window.webContents.once('did-finish-load', announceVisibleFrame);
    } else announceVisibleFrame();
  };
  // A stale listener can outlive its window (dev reloads recreate windows):
  // touching window.webContents after destroy throws "Object has been
  // destroyed", so guard first and detach on close.
  const onRendererReady = (event: Electron.IpcMainEvent) => {
    if (window.isDestroyed() || event.sender !== window.webContents) return;
    if (!rendererCommitted) {
      getDiagnostics()?.write('renderer-ready', {
        durationMs: Date.now() - startupStartedAt,
      });
    }
    rendererCommitted = true;
    showWhenComposed();
    afterRendererReady();
  };
  ipcMain.on(DESKTOP_IPC.rendererReady, onRendererReady);
  window.once('ready-to-show', () => {
    readyToShow = true;
    getDiagnostics()?.write('ready-to-show', {
      totalMs: Date.now() - startupStartedAt,
    });
    showWhenComposed();
  });
  showDeadline = setTimeout(
    () => showWhenComposed(true, 'absolute-deadline'),
    Math.max(0, DESKTOP_WINDOW_SHOW_DEADLINE_MS - (Date.now() - startupStartedAt))
  );
  showDeadline.unref();
  return {
    /** The document finished loading: one of the two signals that compose. */
    markRendererLoaded(): void {
      rendererLoaded = true;
    },
    showWhenComposed,
    cancelShowDeadline(): void {
      if (showDeadline) clearTimeout(showDeadline);
      showDeadline = null;
    },
    detach(): void {
      ipcMain.removeListener(DESKTOP_IPC.rendererReady, onRendererReady);
    },
  };
}

export function installRendererLoadDiagnostics(options: {
  window: BrowserWindow;
  local: boolean;
  startupStartedAt: number;
  presentation: () => ReturnType<typeof createWindowPresentation>;
  getDiagnostics: () => DesktopDiagnostics | null;
  getProcessMemory: () => Record<string, unknown>;
  installDesktopMenu: () => void;
  relabelTray: () => void;
  notifyLanguageChanged: () => void;
}): void {
  const { window, local, startupStartedAt, presentation, getDiagnostics } = options;
  window.webContents.on('did-start-loading', () => {
    getDiagnostics()?.write('renderer-load-start', {
      totalMs: Date.now() - startupStartedAt,
    });
  });
  window.webContents.on('dom-ready', () => {
    void refreshNativeUiLanguage(window).then(() => {
      if (!window.isDestroyed()) options.installDesktopMenu();
      options.relabelTray();
      // A language change reloads this window: paired browsers re-read the host's display choice.
      if (local) options.notifyLanguageChanged();
    });
    getDiagnostics()?.write('renderer-dom-ready', {
      totalMs: Date.now() - startupStartedAt,
    });
  });
  window.webContents.on('did-finish-load', () => {
    presentation().markRendererLoaded();
    getDiagnostics()?.write('renderer-load-finished', {
      totalMs: Date.now() - startupStartedAt,
    });
    presentation().showWhenComposed();
  });

  window.on('unresponsive', () => {
    getDiagnostics()?.write('renderer-unresponsive', options.getProcessMemory());
  });
  window.on('responsive', () => {
    getDiagnostics()?.write('renderer-responsive');
  });
}
