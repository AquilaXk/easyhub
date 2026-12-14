import { existsSync } from 'node:fs';
import { app, type BrowserWindow, Notification, powerMonitor, screen, session, shell } from 'electron';
import type { InitializeResponse, WindowFocusEntry } from '../../../../../packages/protocol/src/index.ts';
import { readDisplays } from '../computer/host/display-reads';
import { readComputerPermissions, requestComputerPermissions } from '../computer/host/permission-reads';
import { assertPublicComputerRequest } from '../computer/host/request-policy';
import type { ComputerHost } from '../computer';
import type { ComputerCommand } from '../computer/shared/types';
import { type ConnectionPool, type DesktopConnection, LOCAL_CONNECTION_ID } from '../connections';
import { localizeServerNotice } from '../connections/server-notice-text';
import type { createServerWindows } from '../connections/server-window-record';
import type { DesktopDiagnostics } from '../desktop-diagnostics';
import type { DesktopPet } from '../desktop-pet-window';
import { errorDiagnosticFields } from '../diagnostic-error';
import { fileSnapshots } from '../file-snapshot';
import { createTranscriptTap } from '../host/browser-engine/transcript';
import { claimResources } from '../host/claim-resources';
import type { createComputerSwitch } from '../host/computer-scope';
import { nativeT } from '../native-i18n';
import type { MacNotificationPanelManager } from '../macos-notification-panel';
import { activateDesktopWindow, openDesktopNotificationSession } from '../notification-window';
import type { ProtocolConnection } from '../protocol/connection';
import { createLocalHostRole, readOrCreateHostId } from '../protocol/desktop-host-wiring';
import type { RemoteHostWindows } from '../remote-host-windows';
import { showRemoteScreenIndicator } from '../remote-screen/screen-indicator';
import { screenSessionIds } from '../screen-sessions';
import { desktopUpdater } from '../updater';
import type { DesktopVisualize } from '../visualize/host';
import type { BrowserHost } from '../browser/host-types';

export function createFocusConnectionWindow(options: {
  connectionWindows: Map<string, BrowserWindow>;
  connectionPool: ConnectionPool<DesktopConnection>;
  localConnection: DesktopConnection;
  showConnectionWindow: (connection: DesktopConnection) => Promise<void>;
}) {
  /** Shows a connection's window (`local` is the main window), on `sessionId` when one is named. */
  return function focusConnectionWindow(connectionId: string, sessionId: string | undefined): void {
    const window = options.connectionWindows.get(connectionId);
    if (!window || window.isDestroyed()) {
      const connection =
        connectionId === LOCAL_CONNECTION_ID ? options.localConnection : options.connectionPool.get(connectionId);
      if (!connection) return;
      void options
        .showConnectionWindow(connection)
        .then(() => {
          const shown = options.connectionWindows.get(connectionId);
          if (sessionId && shown && !shown.isDestroyed()) openDesktopNotificationSession(shown, sessionId);
        })
        .catch(() => {});
      return;
    }
    if (!sessionId || !openDesktopNotificationSession(window, sessionId)) activateDesktopWindow(window);
  };
}

export function createWindowFocusPublisher(
  getHostRole: () => ReturnType<typeof createLocalHostRole>,
  connectionWindows: Map<string, BrowserWindow>
) {
  /** Every window's state for the core's server notifier (`host/state/set` windowFocus, a method every core serves). */
  return function publishWindowFocus(): void {
    const windowHost = getHostRole().host.windowHost;
    if (!windowHost) return;
    const windows: WindowFocusEntry[] = [];
    for (const [connectionId, window] of connectionWindows) {
      if (window.isDestroyed()) continue;
      const sessionIds = screenSessionIds(window);
      windows.push({
        connectionId,
        visible: window.isVisible() && !window.isMinimized(),
        focused: window.isFocused(),
        sessionIds,
      });
    }
    windowHost.publishFocus(windows);
  };
}

export function createAppHostRole(options: {
  localProtocol: ProtocolConnection;
  desktopUserData: string;
  coreInitialized: Map<string, InitializeResponse>;
  connectionWindows: Map<string, BrowserWindow>;
  serverWindowTokens: WeakMap<BrowserWindow, string>;
  closingByCore: WeakSet<BrowserWindow>;
  getServerWindows: () => ReturnType<typeof createServerWindows>;
  visualize: DesktopVisualize;
  computerSwitch: ReturnType<typeof createComputerSwitch>;
  reportVisualizePublishFailure: (target: 'host', error: unknown) => void;
  trayIconPath: () => string | null;
  playNotificationSound: (volume?: number) => Promise<string>;
  getMacNotificationPanel?: () => MacNotificationPanelManager | null;
  useMacNotificationPanel?: () => boolean;
  activatePrimary: (threadId?: string) => void;
  focusConnectionWindow: (connectionId: string, sessionId: string | undefined) => void;
  getBrowserHost: () => BrowserHost | null;
  getComputerHost: () => ComputerHost | null;
  getComputerControlEnabled: () => boolean;
  getDesktopPet: () => DesktopPet | null;
  getDiagnostics: () => DesktopDiagnostics | null;
}) {
  return createLocalHostRole({
    showScreenIndicator: showRemoteScreenIndicator,
    // Where this desktop keeps what the core launches for ssh (server cores, the askpass helper): sent with host/claim.
    resources: claimResources(app.isPackaged, process.resourcesPath, existsSync),
    protocol: options.localProtocol,
    hostId: readOrCreateHostId(options.desktopUserData),
    browser: () => {
      const host = options.getBrowserHost();
      if (!host) throw new Error('The in-app browser is not open.');
      return host.hostRole();
    },
    // The engine lane's record of every host/browser/* call, for the golden replay: a development build only, into the folder
    // EASYHUB_BROWSER_TRANSCRIPT names (a diagnostics location, not a choice of implementation).
    browserEngineTranscript: createTranscriptTap({
      dir: process.env.EASYHUB_BROWSER_TRANSCRIPT,
      devBuild: !app.isPackaged,
    }),
    visualize: () => ({
      execute: (command) => options.visualize.execute(command),
      exportForDevice: (command) => options.visualize.exportForDevice(command),
      snapshot: () => options.visualize.hostSnapshot(),
    }),
    onVisualizePublishFailed: (error) => options.reportVisualizePublishFailure('host', error),
    onBrowserViewFailed: (error) =>
      options.getDiagnostics()?.write('browser-view-frames-failed', {
        ...errorDiagnosticFields(error),
      }),
    onUpdaterInstallFailed: (error) =>
      options.getDiagnostics()?.write('updater-install-failed', {
        ...errorDiagnosticFields(error),
      }),
    files: () => ({
      captureFileSnapshot: (root, rel, grant) => fileSnapshots.capture(root, rel, grant),
      trashItem: (path) => shell.trashItem(path),
    }),
    resolveProxy: (url) => session.defaultSession.resolveProxy(url),
    computer: {
      permissions: { read: readComputerPermissions, request: requestComputerPermissions },
      // Upload chunks follow this PC's core limit (its initialize answer); the default chunk before the first answer.
      pixels: { blobChunkBytes: () => options.coreInitialized.get(LOCAL_CONNECTION_ID)?.limits?.maxBlobPutChunkBytes },
      environment: {
        ready: app.whenReady(),
        sources: () => ({ power: powerMonitor, screen }),
        onError: (error) => console.warn('[easyhub-computer] environment takeover report failed:', error),
      },
      desktopHostScreen: () => {
        const host = options.getComputerControlEnabled() ? options.getComputerHost() : null;
        if (!host) return null;
        return {
          assertPublic: assertPublicComputerRequest,
          answer: (command, signal) => host.answerBridgeCommand(command as ComputerCommand, signal),
          displays: readDisplays,
        };
      },
      desktopHostCommand: () => {
        const host = options.getComputerControlEnabled() ? options.getComputerHost() : null;
        if (!host) return null;
        return {
          assertPublic: assertPublicComputerRequest,
          answerBridgeCommand: (command, signal) => host.answerBridgeCommand(command as ComputerCommand, signal),
        };
      },
      desktopHostProcessFate: () => (options.getComputerControlEnabled() ? options.getComputerHost() : null),
      computerSwitch: options.computerSwitch,
    },
    notifications: {
      // A server's fixed words arrive in English (its core has no UI language): shown in this PC's.
      // Unsigned macOS builds cannot deliver OS NotificationCenter toasts, so route them to the custom floating panel.
      createNotification: (content) => {
        const localized = localizeServerNotice(content, nativeT);
        if (options.useMacNotificationPanel?.()) {
          const panel = options.getMacNotificationPanel?.();
          if (panel) return panel.createNotification(localized);
        }
        return new Notification({
          ...localized,
          ...(process.platform === 'win32' ? {} : { icon: options.trayIconPath() ?? undefined }),
          silent: process.platform === 'win32',
        });
      },
      ...(process.platform === 'win32' || options.useMacNotificationPanel
        ? {
            playSound: (volume?: number) => {
              if (process.platform === 'win32') return options.playNotificationSound(volume);
              if (options.useMacNotificationPanel?.()) return options.playNotificationSound(volume);
              return Promise.resolve('skipped');
            },
          }
        : {}),
      // A click opens the session the toast names; a session the pet overlay shows has no toast.
      activate: (threadId) => options.activatePrimary(threadId),
      showsThread: (threadId) => options.getDesktopPet()?.showsSession(threadId) ?? false,
      diagnostic: (event, details) => options.getDiagnostics()?.write(event, details),
      translate: (key) => nativeT(key),
      isSupported: () => (options.useMacNotificationPanel?.() ? true : Notification.isSupported()),
      idleSeconds: () => powerMonitor.getSystemIdleTime(),
      // A click on a server's notification brings that server's window forward (on the thread it names).
      focusConnection: (connectionId, threadId) => options.focusConnectionWindow(connectionId, threadId),
    },
    windows: {
      // The core asks for a saved server's window (it has connected the server already): a record is made from the params and its window opens.
      open: async (params) => {
        const existing = options.connectionWindows.get(params.connectionId);
        const opened = await options.getServerWindows().open(params);
        const current = options.connectionWindows.get(params.connectionId);
        if (!opened || !current || current.isDestroyed()) return { opened: false };
        if (params.windowToken) options.serverWindowTokens.set(current, params.windowToken);
        else options.serverWindowTokens.delete(current);
        return { opened: true, created: current !== existing };
      },
      close: (connectionId) => {
        const window = options.connectionWindows.get(connectionId);
        if (window && !window.isDestroyed()) {
          options.closingByCore.add(window);
          // Acknowledge only after this window can no longer be focused by the next open.
          window.destroy();
        }
      },
      focus: (connectionId, sessionId) => options.focusConnectionWindow(connectionId, sessionId),
    },
    updater: {
      check: () => desktopUpdater.check(),
      getState: () => desktopUpdater.getState(),
      confirmBusy: () => desktopUpdater.confirmBusy(),
      install: (confirmed) => desktopUpdater.install(confirmed),
    },
    onClaimFailed: (error) => {
      // A client-library failure's message is a sentence in the UI language: its kind is the field the log is read by.
      const kind = (error as { detail?: { kind?: unknown } } | null)?.detail?.kind;
      options.getDiagnostics()?.write('host-claim-failed', {
        message: error instanceof Error ? error.message : String(error),
        ...(typeof kind === 'string' ? { kind } : {}),
      });
    },
    onHostFault: (where, error) =>
      options.getDiagnostics()?.write('host-handler-failed', {
        where,
        ...errorDiagnosticFields(error),
      }),
  });
}

export function createRemoteHostsController(
  localProtocol: ProtocolConnection,
  preloadPath: string,
  showConnectionSettings: () => void
): () => RemoteHostWindows {
  let remoteHostWindows: Promise<RemoteHostWindows> | null = null;
  return function remoteHostsHandle(): RemoteHostWindows {
    remoteHostWindows ??= (async () => {
      const { createRemoteHostWindows } = await import('../remote-host-windows');
      return createRemoteHostWindows(localProtocol, preloadPath, { showConnectionSettings });
    })();
    const ready = remoteHostWindows;
    return {
      list: async () => (await ready).list(),
      connectByCode: async (code) => (await ready).connectByCode(code),
      open: async (id) => (await ready).open(id),
      forget: async (id) => (await ready).forget(id),
      rename: async (id, name) => (await ready).rename(id, name),
    };
  };
}
