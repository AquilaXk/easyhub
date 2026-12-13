import { join } from 'node:path';
import { app, type BrowserWindow, powerMonitor } from 'electron';
import type { BrowserPermissionPolicy } from '../../shared/browser-permission-policy';
import type { DesktopConnection } from '../connections';
import type { DesktopDiagnostics } from '../desktop-diagnostics';
import { createBrowserHost } from '../browser/host';
import type { BrowserHost } from '../browser/host-types';
import type { BrowserLoginPopup } from '../browser/login-popup';
import { type ComputerHost, createComputerHost } from '../computer';
import { type ComputerUseOverlay, createComputerUseOverlay } from '../computer/overlay';
import { confirmComputerTurnsStopped } from '../computer/overlay/stop-turns';
import type { DesktopPet } from '../desktop-pet-window';
import { createComputerPillControls, createCoreUserControl } from '../host/computer-user-control';
import { attachWindowIdleReclaim, type IdleReclaim } from '../idle-reclaim';
import { allowsTaskbarFlash, type NotificationConversation } from '../notification-decision';
import type { PcAccess } from '../pc-access';
import type { ProtocolConnection } from '../protocol/connection';
import { type createLocalHostRole, readOrCreateHostId } from '../protocol/desktop-host-wiring';
import { onProtocolAttached, publishScreenSessions } from '../protocol/screen-sessions-publish';
import {
  createElectronScreenDisplays,
  createElectronScreenInputHost,
  createPillScreenIndicator,
} from '../remote-screen/screen-electron';
import { createSecureDesktopAdapter } from '../remote-screen/secure-desktop-adapter';
import { createSecureDesktopHelper } from '../remote-screen/secure-desktop-helper';
import { paintedSessionIds, watchScreenSessions } from '../screen-sessions';
import { createSecureDesktopClient, type SecureDesktopInstaller } from '../secure-desktop';
import type { DesktopSettingsStore } from '../settings-store';
import { createTurnAttention, type TurnAttention } from '../turn-attention';
import type { DesktopVisualize } from '../visualize/host';
import { resolveRendererTarget } from './window-policy';

export interface LocalWindowFeatureContext {
  mainDir: string;
  desktopUserData: string;
  localProtocol: ProtocolConnection;
  localService: DesktopConnection['client'];
  hostRole: ReturnType<typeof createLocalHostRole>;
  visualize: DesktopVisualize;
  browserLogin: BrowserLoginPopup;
  settingsStore: DesktopSettingsStore;
  backgroundWindow: { onClose: (event: Electron.Event, hide: () => void) => void };
  accountIsAdmin: () => Promise<boolean | null>;
  secureDesktopInstaller: () => SecureDesktopInstaller;
  windowsPcAccess: () => PcAccess | null;
  pcNotificationView: () => Parameters<typeof allowsTaskbarFlash>[0];
  notificationConversation: (sessionId: string) => NotificationConversation;
  reclaimRendererMemory: (window: BrowserWindow) => Promise<void>;
  getDiagnostics: () => DesktopDiagnostics | null;
  getDesktopPet: () => DesktopPet | null;
  getBrowserControlEnabled: () => boolean;
  getBrowserAutoSignIn: () => boolean;
  getBrowserHidDevices: () => boolean;
  getBrowserPermissionPolicy: () => BrowserPermissionPolicy;
  setBrowserPermissionPolicy: (policy: BrowserPermissionPolicy) => void;
  getComputerControlEnabled: () => boolean;
  getComputerObserveOnly: () => boolean;
  getComputerHost: () => ComputerHost | null;
  setComputerHost: (host: ComputerHost | null) => void;
  getComputerUseOverlay: () => ComputerUseOverlay | null;
  setComputerUseOverlay: (overlay: ComputerUseOverlay | null) => void;
  getBrowserHost: () => BrowserHost | null;
  setBrowserHost: (host: BrowserHost | null) => void;
  appendBrowserHostDisposal: (disposal: Promise<void>) => void;
  setMainWindow: (window: BrowserWindow | null) => void;
  setTurnAttention: (attention: TurnAttention | null) => void;
  getTurnAttention: () => TurnAttention | null;
  getIdleReclaim: () => IdleReclaim | null;
  setIdleReclaim: (reclaim: IdleReclaim | null) => void;
}

export function createWindowsRemoteScreens(ctx: LocalWindowFeatureContext) {
  const environment = {
    isPackaged: app.isPackaged,
    platform: process.platform,
    resourcesPath: process.resourcesPath,
    cwd: process.cwd(),
    programData: process.env.ProgramData,
  };
  return {
    displays: createElectronScreenDisplays(),
    createInputHost: createElectronScreenInputHost,
    secureDesktop: createSecureDesktopHelper({
      adapter: () => createSecureDesktopAdapter(createSecureDesktopClient({ environment })),
      installer: ctx.secureDesktopInstaller(),
    }),
    // The phone's Windows-password fallback goes through the same
    // PC access queue as Approve (revocation rules included).
    pcAccess: {
      accountIsAdmin: ctx.accountIsAdmin,
      approveWithCredential: (request: Parameters<PcAccess['approveWithCredential']>[0]) => {
        const access = ctx.windowsPcAccess();
        if (!access) throw new Error('PC access is unavailable on this platform.');
        return access.approveWithCredential(request);
      },
    },
    indicator: createPillScreenIndicator,
  };
}

export function createLocalComputerUseOverlay(
  ctx: LocalWindowFeatureContext,
  overlayComputerHost: ComputerHost
): ComputerUseOverlay {
  return createComputerUseOverlay(
    createComputerPillControls({
      core: createCoreUserControl((method, params) => ctx.localProtocol.call(method, params)),
      mirror: ctx.hostRole.computerPill,
      abortSession: async (sessionId) => ctx.localService.abortSession(sessionId),
      host: {
        // Control-renderer recovery pauses input without cancelling the task.
        pause: async () => overlayComputerHost.takeOver('user_pause'),
        resume: (generation) => overlayComputerHost.resumeByUser(generation),
        configureIdleResume: (seconds) => overlayComputerHost.configureIdleResume(seconds),
        // Stop native input immediately, independently of the daemon's turn
        // cancellation reply. Only both confirmations may clear the pause.
        async stop(sessionIds) {
          overlayComputerHost.takeOver('user_stop');
          await overlayComputerHost.stopAllSessions(
            confirmComputerTurnsStopped(sessionIds, async (sessionId) => ctx.localService.abortSession(sessionId))
          );
        },
      },
    }),
    app.getLocale(),
    {},
    ctx.hostRole.computerPill
  );
}

export function createLocalBrowserHost(
  ctx: LocalWindowFeatureContext,
  window: BrowserWindow,
  onGuest: (guest: Electron.WebContents) => void
): BrowserHost {
  // Browser pane host: registers this window's browser-pane webviews. The
  // agent bridge (the runtime's `browser` tool) is opt-in and only serves
  // while the Browser Use setting is on, mirroring Computer Use.
  return createBrowserHost(window, {
    hostId: readOrCreateHostId(ctx.desktopUserData),
    // Only this PC's own window has a browser host (server windows refuse the
    // browser pane and agent bridge), so its sessions always work locally.
    remoteSession: false,
    onGuest,
    onDiagnostic: (event, data) => ctx.getDiagnostics()?.write(event, data),
    autoSignIn: () => ctx.getBrowserAutoSignIn(),
    // The core runs a Computer Use saved-login fill; its worker steps go through the computer host.
    savedLoginWorker: {
      run: async (command) => {
        const computerHost = ctx.getComputerHost();
        if (!computerHost) throw new Error('saved_login_unavailable: Computer Use is not running; no input was sent');
        return computerHost.executeSerialized(command as unknown as Parameters<ComputerHost['executeSerialized']>[0]);
      },
    },
    hidDevices: () => ctx.getBrowserHidDevices(),
    permissionPolicy: {
      policy: () => ctx.getBrowserPermissionPolicy(),
      save: (next) => {
        ctx.setBrowserPermissionPolicy(next);
        void ctx.settingsStore.updateBrowserPermissions(next).catch((error: unknown) => {
          ctx.getDiagnostics()?.write('browser-permissions-save-failed', {
            message: error instanceof Error ? error.message : String(error),
          });
        });
      },
    },
    // Live frames and explicit reveal/hide requests reach paired clients
    // through the service, which owns the relay and per-client pacing.
    publishRemoteFrame: (frame) => ctx.hostRole.host.publishRemoteFrame(frame),
    publishRemoteTabs: (tabs) => ctx.hostRole.host.publishRemoteTabs(tabs),
    // The streamed page's document and geometry reach the core as `host/browser/page`.
    onStreamedPageChanged: (sessionId) => ctx.hostRole.host.streamedPageChanged(sessionId),
    publishRemoteImportProgress: async (progress) => {
      await ctx.localService.invokeDesktopOperation('browserRemoteImportProgress', [progress]);
    },
    // The WebRTC live view: signals to one phone go through the service's
    // relay; the peer connections run in a hidden sender window.
    remoteWebrtc: {
      sendSignal: (clientId, signal) =>
        ctx.localService.invokeDesktopOperation('browserRemoteWebrtcSignal', [clientId, signal]),
      senderPage: (() => {
        const { developmentUrl, rendererUrl } = resolveRendererTarget(ctx.mainDir);
        return {
          developmentUrl: developmentUrl ? rendererUrl.href : undefined,
          file: join(ctx.mainDir, '../renderer/remote-webrtc-sender.html'),
        };
      })(),
      screens: process.platform === 'win32' ? createWindowsRemoteScreens(ctx) : undefined,
    },
  });
}

function attachLocalWindowLifecycle(
  ctx: LocalWindowFeatureContext,
  window: BrowserWindow,
  windowBrowserHost: BrowserHost,
  stopScreenSessions: () => void,
  stopSurfaceReport: () => void
): void {
  // Taskbar attention: flash/bounce when the active turn finishes while this
  // window is unfocused; focusing it clears the signal.
  ctx.setTurnAttention(
    createTurnAttention({
      isFocused: () => !window.isDestroyed() && window.isFocused(),
      allows: (sessionId) =>
        allowsTaskbarFlash(ctx.pcNotificationView(), ctx.notificationConversation(sessionId), Date.now()),
      flashFrame: (flag) => {
        if (!window.isDestroyed()) window.flashFrame(flag);
      },
      ...(process.platform === 'darwin'
        ? {
            bounceDock: () => {
              app.dock?.bounce('informational');
            },
          }
        : {}),
    })
  );
  // Background memory reclaim: a heavy session leaves the renderer resident
  // above 1 GB and nothing hands that back while the desktop sits untouched.
  const windowIdleReclaim = attachWindowIdleReclaim(window, {
    reclaim: () => ctx.reclaimRendererMemory(window),
    // Whole seconds, rounded down: the upper bound, so input just before a
    // release never reads as newer than it.
    systemIdleMs: () => (powerMonitor.getSystemIdleTime() + 1) * 1000,
  });
  ctx.setIdleReclaim(windowIdleReclaim);
  window.on('focus', () => {
    ctx.getTurnAttention()?.onFocus();
  });
  window.on('close', (event) => {
    ctx.backgroundWindow.onClose(event, () => window.hide());
  });
  window.on('closed', () => {
    if (ctx.getIdleReclaim() === windowIdleReclaim) ctx.setIdleReclaim(null);
    stopScreenSessions();
    stopSurfaceReport();
    ctx.getComputerUseOverlay()?.dispose();
    ctx.setComputerUseOverlay(null);
    // This window's host dies with it (macOS 'activate' builds a new one);
    // dispose is idempotent, so a later quit-time dispose is a no-op.
    if (ctx.getBrowserHost() === windowBrowserHost) ctx.setBrowserHost(null);
    // The partition's guards go with the host: a sign-in popup on that partition must not outlive them.
    ctx.browserLogin.closeWindows();
    ctx.appendBrowserHostDisposal(windowBrowserHost.dispose());
    ctx.setMainWindow(null);
    ctx.setTurnAttention(null);
  });
}

/** This PC's window carries the machine's single instances: Computer Use and
 *  its overlay, the Browser Use pane host, taskbar attention, idle reclaim and
 *  the close-to-background behavior. Returns its Browser Use host. */
export function installLocalWindowFeatures(
  ctx: LocalWindowFeatureContext,
  window: BrowserWindow,
  onGuest: (guest: Electron.WebContents) => void
): BrowserHost {
  ctx.setMainWindow(window);
  const stopScreenSessionsBase = publishScreenSessions(
    window,
    (method, params) => ctx.localProtocol?.notify(method, params),
    (listener) => (ctx.localProtocol ? onProtocolAttached(ctx.localProtocol, listener) : () => {})
  );
  const syncVisualizeShown = (): void => {
    void ctx.visualize.setShownSessions(paintedSessionIds(window));
  };
  const stopVisualizeShown = watchScreenSessions(window, syncVisualizeShown);
  const stopScreenSessions = (): void => {
    stopScreenSessionsBase();
    stopVisualizeShown();
    void ctx.visualize.setShownSessions([]);
  };
  window.on('show', syncVisualizeShown);
  window.on('hide', syncVisualizeShown);
  window.on('minimize', syncVisualizeShown);
  window.on('restore', syncVisualizeShown);
  syncVisualizeShown();
  ctx.getDesktopPet()?.attachAppWindow(window);
  let computerHost = ctx.getComputerHost();
  if (!computerHost) {
    computerHost = createComputerHost({
      bridgeEnabled: false,
      observeOnly: ctx.getComputerObserveOnly(),
      onDiagnostic: (event, data) => ctx.getDiagnostics()?.write(event, data),
      // Saved logins in the user's browser follow Browser Use's Auto login.
      savedLoginEnabled: () => ctx.getBrowserAutoSignIn(),
    });
    ctx.setComputerHost(computerHost);
  }
  if (computerHost && !ctx.getComputerUseOverlay()) {
    ctx.setComputerUseOverlay(createLocalComputerUseOverlay(ctx, computerHost));
  }
  computerHost?.setObserveOnly(ctx.getComputerObserveOnly());
  computerHost?.setBridgeEnabled(ctx.getComputerControlEnabled());
  const windowBrowserHost = createLocalBrowserHost(ctx, window, onGuest);
  ctx.setBrowserHost(windowBrowserHost);
  // Explicit reveals and hides reach paired clients as the core's `host/browser/surface` (failed opens are not sent).
  const stopSurfaceReport = ctx.hostRole.host.reportBrowserSurfaces(windowBrowserHost.hostRole().surfaces);
  windowBrowserHost.setBridgeEnabled(ctx.getBrowserControlEnabled());
  attachLocalWindowLifecycle(ctx, window, windowBrowserHost, stopScreenSessions, stopSurfaceReport);
  return windowBrowserHost;
}
