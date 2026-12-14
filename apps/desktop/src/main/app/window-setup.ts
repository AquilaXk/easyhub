import { app, type BrowserWindow, dialog, ipcMain, shell } from 'electron';
import { DESKTOP_IPC } from '../../shared/contract';
import { agentInputInFlight } from '../browser/agent-input';
import type { BrowserHost } from '../browser/host-types';
import type { BrowserLoginPopup } from '../browser/login-popup';
import { readComputerPermissions, requestComputerPermissions } from '../computer/host/permission-reads';
import { electronWindowForNativeId } from '../computer/observation/window-handles';
import {
  type createConnectionIpcRouter,
  type DesktopConnection,
  forwardConnectionLink,
  type WindowRouteRegistry,
} from '../connections';
import type { createServerConnections } from '../connections/server-connections';
import type { createServerHostSettings } from '../connections/server-host-settings';
import type { createServerWindows } from '../connections/server-window-record';
import { installDefaultContextMenu } from '../context-menu';
import type { CorePortRelay } from '../core-port/relay';
import type { DesktopDiagnostics } from '../desktop-diagnostics';
import { registerDesktopIpc } from '../ipc';
import { acknowledgeAnnouncement } from '../launch-version';
import { createLocalStorageRescue, type LocalStorageRescue } from '../local-storage-rescue';
import { nativeT } from '../native-i18n';
import type { ProtocolConnection } from '../protocol/connection';
import type { createLocalHostRole } from '../protocol/desktop-host-wiring';
import type { RemoteHostWindows } from '../remote-host-windows';
import { installRendererConsoleErrorTail } from '../renderer-console-error-tail';
import { desktopUpdater } from '../updater';
import { computerUseOperates, createUserInputReporter, type UserInputReporter } from '../user-input-report';
import { installViewportGuard } from '../viewport-guard';
import type { DesktopVisualize } from '../visualize/host';
import { installWhatsNewAcknowledge } from '../whats-new-acknowledge';
import { installDesktopWindowMaterial } from '../window-options';
import type { persistWindowState } from '../window-state';
import { createRendererDiagnosticListener, currentProcessMemory, currentSystemMemory } from './diagnostics-monitor';
import { installLocalWindowFeatures, type LocalWindowFeatureContext } from './local-features';
import {
  connectionPaneLayoutFile,
  connectionRendererCaches,
  createWindowPresentation,
  installNavigationGuards,
  installRendererCrashRecovery,
  installRendererHangPrompt,
  installRendererLoadDiagnostics,
  pinShellZoom,
} from './window-policy';

export interface WindowSetupContext {
  windowRoutes: WindowRouteRegistry;
  connectionWindows: Map<string, BrowserWindow>;
  ipcRouter: ReturnType<typeof createConnectionIpcRouter>;
  corePortRelay: CorePortRelay;
  localProtocol: ProtocolConnection;
  localService: DesktopConnection['client'];
  hostRole: ReturnType<typeof createLocalHostRole>;
  browserLogin: BrowserLoginPopup;
  visualize: DesktopVisualize;
  serverHostSettings: ReturnType<typeof createServerHostSettings>;
  serverWindows: ReturnType<typeof createServerWindows>;
  serverConnections: ReturnType<typeof createServerConnections<DesktopConnection>>;
  serverWindowTokens: WeakMap<BrowserWindow, string>;
  closingByCore: WeakSet<BrowserWindow>;
  userInputReporters: Set<UserInputReporter>;
  windowStates: Map<BrowserWindow, ReturnType<typeof persistWindowState>>;
  windowIpcDisposers: Map<BrowserWindow, () => void>;
  interfaceReloads: WeakMap<BrowserWindow, () => void>;
  localWindowFeatureContext: LocalWindowFeatureContext;
  remoteHostsHandle: () => RemoteHostWindows;
  profileFileFailure: (
    event: string,
    details?: Record<string, string>
  ) => (stage: 'read' | 'write', error: unknown) => void;
  launchVersionPath: () => string;
  launchRecordWriteFailure: (error: unknown) => void;
  getLaunchFollowsUpdate: () => Promise<boolean> | null;
  getLocalCoreConfirmation: () => (() => Promise<void>) | undefined;
  playNotificationSound: (volume?: number, options?: { ok?: boolean }) => Promise<string>;
  useMacNotificationPanel?: () => boolean;
  desktopWindowHeldHidden: boolean;
  writeBootDiagnostic: (event: string, data: Record<string, unknown>) => void;
  publishWindowFocus: () => void;
  installDesktopMenu: () => void;
  relabelTray: () => void;
  startDaemonService: () => void;
  scheduleDeferredDesktopServices: (window: BrowserWindow) => void;
  appendWindowStateFlush: (flush: Promise<void>) => void;
  noteQuitCause: (cause: string) => void;
  approveQuit: () => void;
  isQuitApproved: () => boolean;
  isQuitAfterDispose: () => boolean;
  getDiagnostics: () => DesktopDiagnostics | null;
  getCrashReporterStatus: () => string;
}

function reportWindowFocusChanges(window: BrowserWindow, publishWindowFocus: () => void): void {
  window.on('show', publishWindowFocus);
  window.on('hide', publishWindowFocus);
  window.on('focus', publishWindowFocus);
  window.on('blur', publishWindowFocus);
  window.on('minimize', publishWindowFocus);
  window.on('restore', publishWindowFocus);
  publishWindowFocus();
}

/** This window's handler table: one ipcMain registration per channel serves
 *  every window, and the router hands each call to its sender's table.
 *  Returns the disposer for both. */
function installWindowIpc(
  ctx: WindowSetupContext,
  window: BrowserWindow,
  connection: DesktopConnection,
  windowBrowserHost: BrowserHost | null,
  localStorageRescue: LocalStorageRescue
): () => void {
  const local = connection.kind === 'local';
  const ipcScope = ctx.ipcRouter.scope(window.webContents.id, connection.id);
  const removeWindowIpc = registerDesktopIpc(window, connection.client, {
    app,
    translateUi: nativeT,
    ipcMain: ipcScope,
    dialog,
    shell,
    connectionKind: connection.kind,
    serverId: connection.id,
    // A server window's model calls run on this PC's sign-ins (model proxy,
    // filtered by the host's provider list): their quota is this PC's.
    pcHost: {
      invokeCapability: (capability, args, sessionId) => ctx.localService.invokeCapability(capability, args, sessionId),
      readCapabilities: (requests) => ctx.localService.readCapabilities(requests),
      // A server on its own logins reads its own quota.
      inUse: () => !ctx.serverHostSettings.modelAccess(connection.id).serverLogin,
      isProviderAllowed: (provider) => {
        const allowed = ctx.serverHostSettings.modelAccess(connection.id).allowedProviders;
        return allowed === null || allowed.includes(provider);
      },
    },
    protocol: connection.protocol,
    pcCore: ctx.localProtocol,
    ...(local ? { prepareConfirmedAllowAllActions: ctx.getLocalCoreConfirmation } : {}),
    corePort: ctx.corePortRelay,
    // The updater and the notification sound are this PC's: a server window
    // gets neither (its channels are refused by the feature gates).
    ...(local && (process.platform === 'win32' || ctx.useMacNotificationPanel?.())
      ? { previewNotificationSound: () => ctx.playNotificationSound(undefined, { ok: true }) }
      : {}),
    ...(local ? { updater: desktopUpdater } : {}),
    // This PC's settings, Browser Use, Computer Use and phone access exist only
    // in this PC's window; a server window refuses them (feature gates).
    ...(windowBrowserHost
      ? {
          browserHost: windowBrowserHost,
          browserLogin: ctx.browserLogin,
          computer: {
            readPermissions: readComputerPermissions,
            requestPermissions: requestComputerPermissions,
          },
          visualize: ctx.visualize,
        }
      : {}),
    remoteHosts: ctx.remoteHostsHandle(),
    paneLayoutFile: connectionPaneLayoutFile(connection, ctx.profileFileFailure('pane-layout-file-failed')),
    rendererCaches: connectionRendererCaches(connection, ctx.profileFileFailure),
    localStorageRescue,
  });
  return () => {
    removeWindowIpc();
    ipcScope.dispose();
  };
}

function installWindowCloseCleanup(
  ctx: WindowSetupContext,
  window: BrowserWindow,
  connection: DesktopConnection,
  windowState: ReturnType<typeof persistWindowState>,
  presentation: ReturnType<typeof createWindowPresentation>,
  onRendererDiagnostic: ReturnType<typeof createRendererDiagnosticListener>
): void {
  window.on('closed', () => {
    presentation.cancelShowDeadline();
    ctx.getDiagnostics()?.write('window-closed');
    presentation.detach();
    ipcMain.removeListener(DESKTOP_IPC.rendererDiagnostic, onRendererDiagnostic);
    ctx.windowStates.delete(window);
    ctx.appendWindowStateFlush(windowState.flush().finally(() => windowState.dispose()));
    ctx.windowIpcDisposers.get(window)?.();
    ctx.windowIpcDisposers.delete(window);
    const current = ctx.connectionWindows.get(connection.id) === window;
    if (current) ctx.connectionWindows.delete(connection.id);
    ctx.publishWindowFocus();
    if (connection.kind !== 'local') {
      if (current) {
        ctx.serverWindows.release(connection.id);
        void ctx.serverConnections.detach(connection.id).catch((error: unknown) => {
          console.error(`Failed to detach from ${connection.name}:`, error);
        });
      }
      ctx.hostRole.host.windowHost?.windowClosed(
        connection.id,
        !ctx.isQuitApproved() && !ctx.closingByCore.has(window),
        ctx.serverWindowTokens.get(window)
      );
    }
  });
}

/** Wires routes, IPC, diagnostics, recovery, guards, presentation, and navigation for a newly created BrowserWindow. */
export async function wireCreatedWindow(
  ctx: WindowSetupContext,
  options: {
    window: BrowserWindow;
    connection: DesktopConnection;
    local: boolean;
    startupStartedAt: number;
    windowState: ReturnType<typeof persistWindowState>;
    developmentUrl: string | undefined;
    packagedRendererPath: string;
    rendererUrl: URL;
    isAllowedNavigation: (candidate: string) => boolean;
  }
): Promise<void> {
  const {
    window,
    connection,
    local,
    startupStartedAt,
    windowState,
    developmentUrl,
    packagedRendererPath,
    rendererUrl,
    isAllowedNavigation,
  } = options;
  // Routed before anything can load: every IPC call from this window is
  // answered by this connection, and nothing else.
  ctx.windowRoutes.register(window.webContents, connection.id);
  ctx.connectionWindows.set(connection.id, window);
  // The core's server notifier asks whether a window is on screen (windowFocus).
  reportWindowFocusChanges(window, ctx.publishWindowFocus);
  installDesktopWindowMaterial(window, ctx.writeBootDiagnostic);
  // The user's operations in this window reach its connection's runtime.
  const inputReporter = createUserInputReporter({
    report: (at) => connection.protocol?.noteUserInput(at),
  });
  // Not while Computer Use is executing a command against this window (its
  // Browser Use pages, which live inside it, follow the same rule).
  const computerUseOnWindow = () => computerUseOperates(ctx.hostRole.computerPill, electronWindowForNativeId, window);
  inputReporter.watch(window.webContents, computerUseOnWindow);
  ctx.userInputReporters.add(inputReporter);
  window.once('closed', () => {
    inputReporter.stop();
    ctx.userInputReporters.delete(inputReporter);
  });
  ctx.windowStates.set(window, windowState);
  // A person's input on a Browser Use page counts; the agent's (and a paired
  // phone's) CDP input raises the same events and is excluded while in flight,
  // as the pane's own takeover rule does (browser/native-view.ts watch).
  const windowBrowserHost = local
    ? installLocalWindowFeatures(ctx.localWindowFeatureContext, window, (guest) => {
        const unwatch = inputReporter.watch(guest, () => agentInputInFlight(guest) || computerUseOnWindow());
        guest.once('destroyed', unwatch);
      })
    : null;
  if (!local) window.webContents.on('will-attach-webview', (event) => event.preventDefault());
  // A dead capture/automation CDP client can leave the renderer frozen at a
  // synthetic viewport (observed 800x600) while the native window resizes —
  // the guard detects the persistent mismatch and self-heals.
  installViewportGuard(window);
  // Windows logoff/shutdown: the OS ends the session, nobody is asked.
  window.on('session-end', () => {
    ctx.noteQuitCause('os-session-end');
    ctx.approveQuit();
  });
  pinShellZoom(window);
  const reloadRenderer = () => {
    if (ctx.isQuitApproved() || ctx.isQuitAfterDispose() || window.isDestroyed() || window.webContents.isDestroyed())
      return;
    window.webContents.reload();
  };
  const localStorageRescue = createLocalStorageRescue({
    endRenderer: () => {
      if (!window.isDestroyed() && !window.webContents.isDestroyed()) window.webContents.forcefullyCrashRenderer();
    },
    report: (details) => ctx.getDiagnostics()?.write('local-storage-backend-lost', details),
  });
  const disposeWindowIpc = installWindowIpc(ctx, window, connection, windowBrowserHost, localStorageRescue);
  // A server window hears that the saved hosts changed; its link and notices, its OS notifications and its reopening at the
  // next launch are the core's.
  const stopLinkForward = local ? () => {} : forwardConnectionLink(window.webContents);
  ctx.windowIpcDisposers.set(window, () => {
    disposeWindowIpc();
    stopLinkForward();
  });
  ctx.getDiagnostics()?.write('window-created', {
    totalMs: Date.now() - startupStartedAt,
  });

  const onRendererDiagnostic = createRendererDiagnosticListener(
    window,
    connection,
    ctx.writeBootDiagnostic,
    ctx.getDiagnostics
  );
  ipcMain.on(DESKTOP_IPC.rendererDiagnostic, onRendererDiagnostic);
  // The renderer's notice was on screen: retire the pending update announcement.
  if (local) {
    installWhatsNewAcknowledge(ipcMain, window, {
      version: app.getVersion(),
      launchRecorded: () => Promise.resolve(ctx.getLaunchFollowsUpdate()),
      acknowledge: (version) => acknowledgeAnnouncement(ctx.launchVersionPath(), version, ctx.launchRecordWriteFailure),
    });
  }
  ctx.getDiagnostics()?.write('ipc-ready', {
    totalMs: Date.now() - startupStartedAt,
  });

  installRendererConsoleErrorTail(window.webContents, startupStartedAt, (fields) =>
    ctx.getDiagnostics()?.write('renderer-console-error', fields)
  );
  installDefaultContextMenu(window.webContents);

  installRendererLoadDiagnostics({
    window,
    local,
    startupStartedAt,
    presentation: () => presentation,
    getDiagnostics: ctx.getDiagnostics,
    getProcessMemory: () => currentProcessMemory(ctx.windowRoutes),
    installDesktopMenu: ctx.installDesktopMenu,
    relabelTray: ctx.relabelTray,
    notifyLanguageChanged: () => {
      void ctx.localService.invokeDesktopOperation('notifySettingsChanged', ['desktop']).catch(() => {});
    },
  });
  let reloadRequested = false;
  installRendererCrashRecovery({
    window,
    reloadRenderer,
    followsStorageLoss: localStorageRescue.exited,
    followsReloadRequest: () => {
      const requested = reloadRequested;
      reloadRequested = false;
      return requested;
    },
    isQuitting: ctx.isQuitAfterDispose,
    getDiagnostics: ctx.getDiagnostics,
    getProcessMemory: () => currentProcessMemory(ctx.windowRoutes),
    getSystemMemory: currentSystemMemory,
    getCrashReporterStatus: ctx.getCrashReporterStatus,
  });
  // A reload the user asked for. A hung renderer loads nothing, so a live one is ended and the recovery above loads the
  // interface in a new one; one that already ended is loaded again as it is.
  const reloadInterface = () => {
    if (ctx.isQuitApproved() || ctx.isQuitAfterDispose() || window.isDestroyed() || window.webContents.isDestroyed())
      return;
    if (window.webContents.isCrashed()) {
      reloadRenderer();
      return;
    }
    reloadRequested = true;
    window.webContents.forcefullyCrashRenderer();
  };
  ctx.interfaceReloads.set(window, reloadInterface);
  installRendererHangPrompt({
    window,
    reloadInterface,
    isQuitting: () => ctx.isQuitApproved() || ctx.isQuitAfterDispose(),
    getDiagnostics: ctx.getDiagnostics,
  });

  installNavigationGuards(window, isAllowedNavigation);
  const presentation = createWindowPresentation({
    window,
    startupStartedAt,
    desktopWindowHeldHidden: ctx.desktopWindowHeldHidden,
    getDiagnostics: ctx.getDiagnostics,
    afterRendererReady: local
      ? () => {
          // Idempotent fallback for recreated windows; the primary boot starts
          // this concurrently before renderer navigation.
          ctx.startDaemonService();
          ctx.scheduleDeferredDesktopServices(window);
        }
      : () => {},
  });
  installWindowCloseCleanup(ctx, window, connection, windowState, presentation, onRendererDiagnostic);

  try {
    ctx.getDiagnostics()?.write('renderer-navigation-start', {
      totalMs: Date.now() - startupStartedAt,
      development: Boolean(developmentUrl),
    });
    if (developmentUrl) {
      await window.loadURL(rendererUrl.href);
    } else {
      await window.loadFile(packagedRendererPath);
    }
  } catch (error) {
    if (!window.isDestroyed()) window.destroy();
    throw error;
  }
}
