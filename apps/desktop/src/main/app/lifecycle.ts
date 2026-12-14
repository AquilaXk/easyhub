import { existsSync } from 'node:fs';
import { join } from 'node:path';
import { app, type BrowserWindow, powerMonitor } from 'electron';
import type { DesktopAgentPoolRow, DesktopRemoteAccessInfo, DesktopSessionSummary } from '../../shared/contract';
import { setTranscriptReadDiagnosticSink } from '../../shared/transcript-read-diagnostics';
import type { AgentAwakeService } from '../agent-awake';
import type { createBootTimeline } from '../boot-timeline';
import type { BrowserHost } from '../browser/host-types';
import type { BrowserLoginPopup } from '../browser/login-popup';
import { setPageFaultDiagnosticSink } from '../browser/page-fault-diagnostics';
import type { ComputerHost } from '../computer';
import type { DesktopConnection, WindowRouteRegistry } from '../connections';
import type { createServerConnections } from '../connections/server-connections';
import type { CorePortRelay } from '../core-port/relay';
import { scheduleDeferredDesktopServices as scheduleAfterServiceQuiet } from '../deferred-desktop-services';
import { createDesktopDiagnostics, type DesktopDiagnostics } from '../desktop-diagnostics';
import { createDesktopTray, type DesktopTray } from '../desktop-tray';
import type { readActiveGpuFallbackMarker } from '../gpu-recovery';
import { installNativeMenu } from '../menu';
import { flushPaneLayoutFiles } from '../pane-layout-file';
import type { ProtocolConnection } from '../protocol/connection';
import type { createLocalHostRole } from '../protocol/desktop-host-wiring';
import { takeoverGate } from '../takeover-gate';
import type { TurnAttention } from '../turn-attention';
import { startAutoUpdater } from '../updater';
import type { VisualizeBridgeServer } from '../visualize/bridge-server';
import type { DesktopVisualize } from '../visualize/host';
import type { persistWindowState } from '../window-state';
import { currentProcessMemory, currentSystemMemory } from './diagnostics-monitor';

const DESKTOP_DISPOSE_TIMEOUT_MS = 4_000;

export function trayIconPath(): string | null {
  const name = process.platform === 'win32' ? 'easyhub.ico' : 'easyhub.png';
  return (
    [...(app.isPackaged ? [join(process.resourcesPath, name)] : []), join(app.getAppPath(), 'build', name)].find(
      (candidate) => existsSync(candidate)
    ) ?? null
  );
}

/** Windows and Linux carry a tray icon from launch, whatever the close
 *  setting; macOS has its Dock icon. */
export function createTrayController(options: {
  isQuitApproved: () => boolean;
  activatePrimaryWindow: () => void;
  getMainWindow: () => BrowserWindow | null;
  interfaceReloads: WeakMap<BrowserWindow, () => void>;
  getDiagnostics: () => DesktopDiagnostics | null;
  noteQuitCause: (cause: string) => void;
}) {
  let desktopTray: DesktopTray | null = null;
  return {
    sync(): void {
      if (options.isQuitApproved() || process.platform === 'darwin' || !app.isReady()) {
        desktopTray?.dispose();
        desktopTray = null;
        return;
      }
      if (desktopTray) return;
      const iconPath = trayIconPath();
      if (!iconPath) return;
      desktopTray = createDesktopTray({
        iconPath,
        open: options.activatePrimaryWindow,
        reload: () => {
          const mainWindow = options.getMainWindow();
          const reload = mainWindow && options.interfaceReloads.get(mainWindow);
          if (!reload) return;
          options.getDiagnostics()?.write('renderer-reload-from-tray');
          reload();
          options.activatePrimaryWindow();
        },
        quit: () => {
          options.noteQuitCause('tray');
          app.quit();
        },
      });
    },
    relabel(): void {
      desktopTray?.relabel();
    },
    dispose(): void {
      desktopTray?.dispose();
      desktopTray = null;
    },
  };
}

async function readRemoteAccessInfo(
  localService: DesktopConnection['client'],
  options?: { activate?: boolean }
): Promise<DesktopRemoteAccessInfo | null> {
  const descriptor = await localService.invokeDesktopOperation('remoteAccessInfo', [options?.activate !== false]);
  const { remoteAccessInfoFromDescriptor } = await import('../remote-access-window');
  return remoteAccessInfoFromDescriptor(descriptor);
}

export function installDesktopAppMenu(
  localService: DesktopConnection['client'],
  getMainWindow: () => BrowserWindow | null
): void {
  installNativeMenu(Boolean(process.env.ELECTRON_RENDERER_URL), {
    // The OS window stays in Electron; the daemon owns both remote transports.
    showRemoteAccess: () => {
      void (async () => {
        const info = await readRemoteAccessInfo(localService);
        if (!info) return;
        const { showRemoteAccessWindow } = await import('../remote-access-window');
        await showRemoteAccessWindow(info, getMainWindow());
      })().catch((error: unknown) => {
        console.error('Failed to open the remote access window:', error);
      });
    },
  });
}

export function createDeferredServicesController(options: {
  localConnection: DesktopConnection;
  localProtocol: ProtocolConnection;
  firstLocalAttachment: Promise<void>;
  getDiagnostics: () => DesktopDiagnostics | null;
  disposeDesktopResources: () => Promise<void>;
  stopLocalCore: () => Promise<void>;
  markQuitAfterDispose: () => void;
}) {
  let deferredServicesPromise: Promise<void> | null = null;
  let deferredServicesScheduled = false;

  function start(): Promise<void> {
    if (deferredServicesPromise) return deferredServicesPromise;
    const startedAt = Date.now();
    options.getDiagnostics()?.write('deferred-services-start', {});
    // The relay starts at core boot from config (remote.enabled); the core is serving once the connection is open.
    deferredServicesPromise = options.localConnection.protocol
      .whenSynced()
      .then(() => {
        options.getDiagnostics()?.write('deferred-services-ready', { durationMs: Date.now() - startedAt });
      })
      .catch((error: unknown) => {
        options.getDiagnostics()?.write('deferred-services-failed', {
          durationMs: Date.now() - startedAt,
          errorName: error instanceof Error ? error.name : typeof error,
        });
        throw error;
      })
      .finally(() => {
        deferredServicesPromise = null;
      });
    return deferredServicesPromise;
  }

  function schedule(window: BrowserWindow): void {
    if (deferredServicesScheduled || deferredServicesPromise) return;
    deferredServicesScheduled = true;
    scheduleAfterServiceQuiet(window, {
      awaitServiceReady: () => options.localConnection.start().catch(() => options.firstLocalAttachment),
      start: () => {
        void start().catch((error: unknown) => {
          console.error('Failed to start deferred Desktop services:', error);
        });
        options.getDiagnostics()?.write('updater-start', {});
        startAutoUpdater(
          async () => {
            await options.disposeDesktopResources();
            // The quit sequence does not run after this (quitAfterDispose), so a core this app started ends here.
            await options.stopLocalCore();
            options.markQuitAfterDispose();
          },
          async () => {
            const update = (await options.localProtocol.call('config/getUpdateSettings', {})) as {
              autoUpdate?: boolean;
            } | null;
            return typeof update?.autoUpdate === 'boolean' ? update.autoUpdate : undefined;
          },
          (message, data) => {
            options.getDiagnostics()?.write('updater', { message, ...data });
          }
        );
      },
      onReady: () => options.getDiagnostics()?.write('deferred-services-quiet-phase', {}),
      onCancelled: () => {
        deferredServicesScheduled = false;
      },
      onError: (error) => {
        options.getDiagnostics()?.write('deferred-services-schedule-failed', {
          errorName: error instanceof Error ? error.name : typeof error,
        });
      },
    });
  }

  return { start, schedule };
}

export function createDesktopResourceDisposer(options: {
  hostRole: ReturnType<typeof createLocalHostRole>;
  eventLoopMonitor: { stop(): void };
  awakeService: AgentAwakeService;
  browserLogin: BrowserLoginPopup;
  visualizeBridge: VisualizeBridgeServer<object>;
  visualize: DesktopVisualize;
  serverConnections: ReturnType<typeof createServerConnections<DesktopConnection>>;
  stopHostListsFeed: () => void;
  corePortRelay: CorePortRelay;
  localConnection: DesktopConnection;
  windowStates: Map<BrowserWindow, ReturnType<typeof persistWindowState>>;
  getWindowStateFlush: () => Promise<void>;
  getBrowserHostDisposal: () => Promise<void>;
  getDiagnostics: () => DesktopDiagnostics | null;
  getBrowserHost: () => BrowserHost | null;
  getComputerHost: () => ComputerHost | null;
  clearDiagnosticsMemoryTimer: () => void;
  disposeIdleReclaim: () => void;
  disposeSubscriptions: () => void;
  disposeComputerUseOverlay: () => void;
  disposeDesktopPet: () => void;
  disposeMacNotificationPanel?: () => void;
}): () => Promise<void> {
  let disposalPromise: Promise<void> | null = null;
  return function disposeDesktopResources(): Promise<void> {
    // Toasts this app still shows go with it.
    options.hostRole.host.closeNotifications();
    options.clearDiagnosticsMemoryTimer();
    options.eventLoopMonitor.stop();
    options.disposeIdleReclaim();
    options.disposeSubscriptions();
    options.browserLogin.dispose();
    takeoverGate.dispose();
    options.awakeService.dispose();
    options.disposeComputerUseOverlay();
    options.disposeDesktopPet();
    options.disposeMacNotificationPanel?.();
    if (!disposalPromise) {
      const diagnostics = options.getDiagnostics();
      diagnostics?.write('desktop-stop');
      // Paired phones' whole-PC screen sessions release their held keys and
      // buttons first, within SCREEN_QUIT_BUDGET_MS (Windows' hung-app timeout)
      // however long the rest of the teardown takes.
      const browserHost = options.getBrowserHost();
      const screensStopped = browserHost?.stopRemoteScreens() ?? Promise.resolve();
      const browserAndComputerCleanup = (async () => {
        await browserHost?.dispose();
        await options.getBrowserHostDisposal();
        await options.getComputerHost()?.dispose();
        await options.visualizeBridge.stop();
        options.visualize.dispose();
      })();
      const cleanup = Promise.all([
        browserAndComputerCleanup,
        // Quit detaches from every server: this process's connections to their cores close (the core closes the tunnels; the servers'
        // daemons keep running).
        options.serverConnections.closeAll(),
        Promise.resolve(options.stopHostListsFeed()),
        Promise.resolve(options.corePortRelay.dispose()),
        options.localConnection.dispose(),
        options.getWindowStateFlush(),
        ...[...options.windowStates.values()].map((state) => state.flush()),
        flushPaneLayoutFiles(),
        diagnostics?.flush(),
      ])
        .then(() => undefined)
        .catch((error: unknown) => {
          console.error('Failed to dispose EasyHub session during quit:', error);
        });
      let timeout: NodeJS.Timeout | null = null;
      const deadline = new Promise<void>((resolve) => {
        timeout = setTimeout(() => {
          diagnostics?.write('desktop-stop-timeout', { timeoutMs: DESKTOP_DISPOSE_TIMEOUT_MS });
          resolve();
        }, DESKTOP_DISPOSE_TIMEOUT_MS);
      });
      disposalPromise = Promise.all([Promise.race([cleanup, deadline]), screensStopped])
        .then(() => undefined)
        .finally(() => {
          if (timeout) clearTimeout(timeout);
        })
        .then(
          () => undefined,
          (error: unknown) => {
            console.error('Failed to detach from the EasyHub core during quit:', error);
          }
        );
    }
    return disposalPromise;
  };
}

/** Opens the desktop's diagnostics log and writes the boot timeline into it. */
export function openDesktopDiagnostics(options: {
  appReadyAt: number;
  desktopProcessStartedAt: number;
  desktopBootId: string;
  desktopBootScenario: string;
  softwareRenderingThisLaunch: boolean;
  crashReporterStatus: string;
  crashReporterErrorName: string;
  gpuFallbackMarker: ReturnType<typeof readActiveGpuFallbackMarker>;
  bootTimeline: ReturnType<typeof createBootTimeline>;
  setDiagnostics: (log: DesktopDiagnostics) => void;
  getDiagnostics: () => DesktopDiagnostics | null;
  reportDaemonServiceStart: () => void;
  startCrashHandlerWatch: () => void;
  eventLoopMonitor: { start(): void };
}): void {
  const log = createDesktopDiagnostics(join(app.getPath('userData'), 'logs', 'desktop-diagnostics.jsonl'), {
    appVersion: app.getVersion(),
    packaged: app.isPackaged,
    bootId: options.desktopBootId,
    ...(options.desktopBootScenario ? { scenario: options.desktopBootScenario } : {}),
  });
  options.setDiagnostics(log);
  setTranscriptReadDiagnosticSink((entry) => {
    options.getDiagnostics()?.write('transcript-read', { ...entry });
  });
  setPageFaultDiagnosticSink((entry) => options.getDiagnostics()?.write('browser-page-fault', { ...entry }));
  log.write('process-entry', {
    occurredAt: new Date(options.desktopProcessStartedAt).toISOString(),
    totalMs: 0,
  });
  log.write('app-ready', {
    totalMs: options.appReadyAt - options.desktopProcessStartedAt,
  });
  // The daemon handshake is already running (started before whenReady);
  // stamp its start into the timeline now that the sink exists.
  options.reportDaemonServiceStart();
  options.bootTimeline.open(log, () =>
    log.write('desktop-start', {
      totalMs: Date.now() - options.desktopProcessStartedAt,
      electronVersion: process.versions.electron,
      chromeVersion: process.versions.chrome,
      nodeVersion: process.versions.node,
      sessionProcess: 'daemon',
      gpuRendering: options.softwareRenderingThisLaunch ? 'software-fallback' : 'hardware',
      crashReporterStatus: options.crashReporterStatus,
      ...(options.crashReporterErrorName ? { crashReporterErrorName: options.crashReporterErrorName } : {}),
      ...(options.gpuFallbackMarker ? { gpuFallbackCrashes: options.gpuFallbackMarker.crashesInWindow } : {}),
    })
  );
  options.startCrashHandlerWatch();
  options.eventLoopMonitor.start();
}

/** Keep-awake, taskbar attention and the turn notifier feed on
 *  the session state, roster and agent pool lanes. */
export function bindSessionLanes(options: {
  localService: DesktopConnection['client'];
  awakeService: AgentAwakeService;
  visualize: DesktopVisualize;
  getTurnAttention: () => TurnAttention | null;
  setLatestSessions: (sessions: readonly DesktopSessionSummary[]) => void;
  setLatestAgentPool: (agents: readonly DesktopAgentPoolRow[]) => void;
}): { unsubscribeAwake: () => void; unsubscribeSessionSources: () => void } {
  // Keep-awake + taskbar attention feed on the same session state lane.
  const unsubscribeAwake = options.localService.subscribe((snapshot) => {
    options.awakeService.onSnapshot(snapshot);
    options.getTurnAttention()?.onSnapshot(snapshot);
  });
  // Every session's roster and the agent pool, not just the active pane:
  // the final-answer rule needs background work as well as turn state.
  const unsubscribeRoster = options.localService.subscribeSessions((sessions) => {
    options.setLatestSessions(sessions);
    // Visualize holds the panel while a session's agent turn runs.
    void options.visualize.observeTurns(sessions);
  });
  const unsubscribeAgents = options.localService.subscribeAgentPool((agents) => {
    options.setLatestAgentPool(agents);
  });
  return {
    unsubscribeAwake,
    unsubscribeSessionSources: () => {
      unsubscribeRoster();
      unsubscribeAgents();
    },
  };
}

/** Sleep, shutdown and network changes keep the relay and server links honest;
 *  a timer samples process memory into the diagnostics log. */
export function startPowerAndMemoryWatch(options: {
  awakeService: AgentAwakeService;
  hostRole: ReturnType<typeof createLocalHostRole>;
  corePortRelay: CorePortRelay;
  windowRoutes: WindowRouteRegistry;
  getDiagnostics: () => DesktopDiagnostics | null;
  getBrowserHost: () => BrowserHost | null;
  noteQuitCause: (cause: string) => void;
  approveQuit: () => void;
}): NodeJS.Timeout {
  // macOS/Linux shutdown or logoff: the OS ends the session, nobody is asked.
  powerMonitor.on('shutdown', () => {
    options.noteQuitCause('os-shutdown');
    options.approveQuit();
  });
  powerMonitor.on('resume', () => {
    // The blocker may have been dropped across sleep; re-assert it, and
    // redial the relay leg instead of waiting for the ping cycle.
    options.awakeService.reevaluate();
    options.hostRole.host.reports.power('resume');
    // A window's core socket may have died silently across sleep: each window's port closes and the window reopens it,
    // reading its state afresh (what the old state bridge's resume resend did).
    options.corePortRelay.closeAll('system resume');
  });
  // The core pauses the server links (host/power): no attempts, no failure shown; on resume each probes before it touches its tunnel.
  powerMonitor.on('suspend', () => {
    options.hostRole.host.reports.power('suspend');
  });
  const timer = setInterval(
    () => {
      options.getDiagnostics()?.write('process-memory', {
        ...currentProcessMemory(options.windowRoutes),
        browserPages: options.getBrowserHost()?.pageRetention() ?? [],
        systemMemory: currentSystemMemory(),
      });
    },
    // EASYHUB_MEMORY_SAMPLE_MS shortens the period for a development run that attributes memory.
    Math.max(2_000, Number(process.env.EASYHUB_MEMORY_SAMPLE_MS) || 5 * 60 * 1000)
  );
  timer.unref();
  return timer;
}
