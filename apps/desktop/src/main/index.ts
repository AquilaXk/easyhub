import { existsSync, watch as watchDirectory } from 'node:fs';
import { hostname } from 'node:os';
import { join, resolve } from 'node:path';
import {
  app,
  BrowserWindow,
  clipboard,
  crashReporter,
  ipcMain,
  Notification,
  powerSaveBlocker,
  screen,
  session,
} from 'electron';
import type { InitializeResponse } from '@easyhub/protocol';
import { watchCore } from '../../../../packages/protocol-client/src/launch/ensure-core.mjs';
import { createLinkLog } from '../../../../packages/protocol-client/src/link-log.mjs';
import { defaultBrowserPermissionPolicy } from '../shared/browser-permission-policy';
import {
  DESKTOP_IPC,
  type DesktopAgentPoolRow,
  type DesktopSessionSummary,
  type DesktopSettings,
  NOTIFICATION_VOLUME_DEFAULT,
} from '../shared/contract';
import {
  ensurePrivateRuntimeRoot,
  resolveRuntimeRoot,
} from '../shared/desktop-runtime/runtime/shared/runtime-root.mjs';
import type { RemoteControllerKeyRecord, RemoteControllerKeysOwed } from '../shared/remote-controller-key';
import type { VisualizeHostEvent } from '../shared/visualize';
import { AgentAwakeService } from './agent-awake';
import { adoptLoginShellEnvironment, enableMainCompileCache, initializePostLockBootstrap } from './app/bootstrap-env';
import {
  createEventLoopMonitor,
  createGpuCrashHandler,
  currentSystemMemory,
  reclaimRendererMemory,
} from './app/diagnostics-monitor';
import {
  createAppHostRole,
  createFocusConnectionWindow,
  createRemoteHostsController,
  createWindowFocusPublisher,
} from './app/host-role-wiring';
import {
  bindSessionLanes,
  createDeferredServicesController,
  createDesktopResourceDisposer,
  createTrayController,
  installDesktopAppMenu,
  openDesktopDiagnostics,
  startPowerAndMemoryWatch,
  trayIconPath,
} from './app/lifecycle';
import type { LocalWindowFeatureContext } from './app/local-features';
import { configureBrowserApprovalHooks, wireLocalProtocolEvents } from './app/protocol-events';
import {
  connectionPartition,
  connectionStorageKey,
  connectionWindowStatePath,
  createRendererSessionPolicyInstaller,
  resolveRendererTarget,
} from './app/window-policy';
import { wireCreatedWindow, type WindowSetupContext } from './app/window-setup';
import { createBackgroundWindow } from './background-window';
import { createBootTimeline } from './boot-timeline';
import { bridgeDiscoveryDirectory } from './bridge/discovery-file';
import { approvalSurfaceSessionId } from './browser/approval-requester';
import { browserUrlPolicyFromEnvironment } from './browser/host-policy';
import { BROWSER_PARTITION, type BrowserHost } from './browser/host-types';
import { createBrowserLoginPopup } from './browser/login-popup';
import { loginTakeoverOf } from './browser/login-takeover';
import { removeRetiredCookieImportFiles } from './browser/retired-import-files';
import type { ComputerHost } from './computer';
import { createBridgeServer as createComputerBridge } from './computer/bridge/bridge-server';
import { requestComputerPermissions } from './computer/host/permission-reads';
import { bindSavedLoginOwner } from './computer/host/saved-login-owner';
import type { ComputerUseOverlay } from './computer/overlay';
import {
  ConnectionError,
  ConnectionPool,
  createConnectionIpcRouter,
  createConnectionWindowOpener,
  createDesktopConnection,
  type DesktopConnection,
  type DesktopConnectionDependencies,
  LOCAL_CONNECTION_ID,
  registerConnectionLinkIpc,
  resolveWindowConnection,
  WindowRouteRegistry,
} from './connections';
import { createServerConnections } from './connections/server-connections';
import { createServerHostSettings } from './connections/server-host-settings';
import { createServerWindows, openEnvSshTarget } from './connections/server-window-record';
import { coreLocalPages, createCoreLocalPages, setCoreLocalPages } from './core-local-pages';
import { observeCoreForMain } from './core-observers';
import { BootReports } from './core-port/boot-progress';
import { watchRecovery } from './core-port/failure-recovery';
import { CorePortRelay } from './core-port/relay';
import { watchCrashHandler } from './crash-handler-watch';
import {
  parseDeepLinkUrl,
  parseLaunchArgs,
  registerDeepLinkProtocolClient,
  registerLinuxAppImageDesktopEntry,
} from './deep-link';
import type { DesktopDiagnostics } from './desktop-diagnostics';
import { desktopIdentity } from './desktop-identity';
import { createDesktopPet, type DesktopPet, type PetWindow } from './desktop-pet-window';
import { DetachedWindowManager } from './detached-windows';
import { displayExitCode } from './desktop-service-client';
import { errorDiagnosticFields } from './diagnostic-error';
import { createComputerSwitch } from './host/computer-scope';
import { HOST_CAPABILITIES } from './host/connection';
import { readHostWindowDisplayPreferences } from './host-display-preferences';
import { notifyHostListsChanged } from './host-lists-changed';
import type { IdleReclaim } from './idle-reclaim';
import { disposeSharedImageWorker } from './image-worker';
import { LAUNCH_VERSION_FILE, recordLaunchVersion } from './launch-version';
import { isUnsignedMacApp, primeMacCodeSignature } from './macos-code-signature';
import type { MacNotificationPanelManager } from './macos-notification-panel';
import { createElectronMacNotificationPanel } from './macos-notification-panel-window';
import { MEDIA_SCHEME, registerMediaProtocol, registerMediaScheme } from './media-protocol';
import { readDesktopModelBootstrapSnapshot } from './model-bootstrap';
import { nativeT } from './native-i18n';
import { type NotificationConversation, notificationConversationOf } from './notification-decision';
import { notificationSoundPath, playWindowsNotificationSound, scaledNotificationSound } from './notification-sound';
import {
  activateDesktopWindow,
  createPrimaryWindowActivation,
  openDesktopNotificationSession,
} from './notification-window';
import { createPcAccess, type PcAccess, pendingRevokesFile } from './pc-access';
import { createPcNotificationView } from './pc-notification-view';
import { tagRendererSurface } from './process-memory-diagnostics';
import { createProtocolConnection } from './protocol/connection';
import { reportDefaultsSeparation } from './protocol/defaults-separation';
import {
  type CoreBlockAccess,
  type CoreProcess,
  coreBinaryPath,
  coreEnvironment,
  coreExit,
  coreLaunchPath,
  desktopConfirmationWriter,
  forceEndCore,
  readCoreState,
  requestCoreStop,
  resolveCoreBlock,
  resolveLocalCore,
  retireLegacyDaemon,
} from './protocol/local-core';
import { openCore } from './protocol/open-core';
import { adoptProfileIfBehind } from './protocol/profile-adopt';
import { onProtocolAttached } from './protocol/screen-sessions-publish';
import { createVisualizePublisher } from './protocol/visualize-publish';
import type { WsEndpoint } from './protocol/ws-connector';
import { type QuitFileWatcherHandle, watchQuitRequestFile } from './quit-file-watch';
import { createDesktopQuitSequence, stopCoreForQuit } from './quit-sequence';
import { watchHostListsFeed } from './remote-hosts';
import { inlineBootScriptHash, withInlineBootScript } from './renderer-csp';
import { type SecureDesktopInstaller, secureDesktopInstallerFor } from './secure-desktop';
import { createAccountAdminCheck } from './secure-desktop/account-admin';
import { hostDeviceName } from './session-device';
import { DesktopSettingsStore, desktopSettingsPort } from './settings-store';
import { captureTakeoverOrDecline } from './takeover-capture';
import { TAKEOVER_EXPIRED_REASON, takeoverGate } from './takeover-gate';
import { createTakeoverStateHandler } from './takeover-state';
import type { TurnAttention } from './turn-attention';
import { desktopUpdater } from './updater';
import { coreLaunches } from './updater-core';
import type { UserInputReporter } from './user-input-report';
import { VisualizeBridgeServer } from './visualize/bridge-server';
import { createDesktopVisualize } from './visualize/host';
import {
  configureTitleBarThemePersistence,
  DESKTOP_WINDOW_OPTIONS,
  initialTitleBarWindowOverrides,
} from './window-options';
import { clampBoundsToWorkArea, persistWindowState, readWindowState } from './window-state';

let quitCause: string | null = null;
function noteQuitCause(cause: string): void {
  quitCause ??= cause;
}

const desktopProcessStartedAt = Date.now();
// A closed launcher stdio pipe makes every later console write raise EPIPE, and an unhandled stream error becomes
// Electron's fatal main-process dialog.
for (const stream of [process.stdout, process.stderr]) {
  stream?.on?.('error', () => {
    /* dead stdio pipe: logging is best-effort */
  });
}
enableMainCompileCache();
const desktopBootId = `${desktopProcessStartedAt.toString(36)}-${process.pid.toString(36)}`;
const desktopBootScenario = String(process.env.EASYHUB_BOOT_SCENARIO || '')
  .replace(/[^A-Za-z0-9_.:-]/g, '')
  .slice(0, 80);
// Start checks (app-start.electron.test.mjs) run the whole app with its window held off every display: the boot, the
// renderer handshake and the core connection happen as usual, only the show step is skipped.
const desktopWindowHeldHidden = process.env.EASYHUB_DESKTOP_HIDDEN_WINDOW === '1';

// Unpackaged Electron derives userData from the package name (@easyhub/desktop); pin it to the packaged app's profile.
const PACKAGED_USER_DATA_DIRECTORY = 'easyhub-desktop';
if (process.env.EASYHUB_DESKTOP_USER_DATA) {
  app.setPath('userData', resolve(process.env.EASYHUB_DESKTOP_USER_DATA));
  if (!process.env.EASYHUB_DATA_DIR && !process.env.EASYHUB_BRIDGE_DISCOVERY_DIR) {
    process.env.EASYHUB_BRIDGE_DISCOVERY_DIR = join(app.getPath('userData'), 'bridges');
  }
} else if (!app.isPackaged) {
  app.setPath('userData', join(app.getPath('appData'), PACKAGED_USER_DATA_DIRECTORY));
}

// Branding must not relocate an existing profile. Development and notification
// probes must never register electron.exe under the installed sender identity.
const desktopBrand = desktopIdentity(app.isPackaged ? 'installed' : 'development');
const desktopUserData = app.getPath('userData');
// With no window to close, a start check ends the app by creating this file in its profile
// (watched off the main thread via async fs.watch + async stat fallback).
let quitFileWatcher: QuitFileWatcherHandle | null = null;
if (desktopWindowHeldHidden) {
  quitFileWatcher = watchQuitRequestFile({
    directory: desktopUserData,
    onQuitRequest: () => {
      noteQuitCause('quit-request-file');
      app.quit();
    },
  });
}
const initialLaunchArgs = parseLaunchArgs(process.argv);
app.setName(desktopBrand.name);
app.setPath('userData', desktopUserData);

// Decided before anything touches the core: a second launch does nothing to it and exits without the quit sequence.
const holdsSingleInstanceLock = app.requestSingleInstanceLock();
if (!holdsSingleInstanceLock) {
  // The dev shell now shares the installed app's profile, so a running
  // EasyHub holds the lock. Say so instead of exiting silently.
  if (!app.isPackaged) {
    console.error(
      'EasyHub desktop: another instance already owns the shared user profile. ' +
        'Close the running app, or set EASYHUB_DESKTOP_USER_DATA to run an isolated profile.'
    );
  }
  app.exit(0);
}

let crashReporterStatus = process.platform === 'win32' ? 'start-failed' : 'not-required';
let crashReporterErrorName = '';
if (holdsSingleInstanceLock && process.platform === 'win32') {
  try {
    // Keep reports local: the handler must exist before any renderer starts,
    // but EasyHub never uploads a user's dump without an explicit future policy.
    crashReporter.start({
      uploadToServer: false,
      productName: 'EasyHub',
      globalExtra: { bootId: desktopBootId },
    });
    crashReporterStatus = 'local';
  } catch (error) {
    crashReporterErrorName = error instanceof Error ? error.name : typeof error;
    console.warn('EasyHub desktop crash handler failed to start:', error);
  }
}

const executableSuffix = process.platform === 'win32' ? '.exe' : '';
if (!process.env.EASYHUB_COMPUTER_BIN) {
  const computerHelperName = `easyhub-computer${executableSuffix}`;
  const computerBackend = app.isPackaged
    ? join(process.resourcesPath, 'native-tools', computerHelperName)
    : join(app.getAppPath(), '..', '..', 'native', 'easyhub-computer', 'target', 'release', computerHelperName);
  if (existsSync(computerBackend)) process.env.EASYHUB_COMPUTER_BIN = computerBackend;
}

const boot = {
  ...initializePostLockBootstrap(executableSuffix),
  get crashReporterStatus() {
    return crashReporterStatus;
  },
  set crashReporterStatus(value: string) {
    crashReporterStatus = value;
  },
  get crashReporterErrorName() {
    return crashReporterErrorName;
  },
};
const { bundledNativeToolKinds, gpuFallbackEnvironment, gpuFallbackMarker, softwareRenderingThisLaunch } = boot;

let launchFollowsUpdate: Promise<boolean> | null = null;
const launchVersionPath = () => join(app.getPath('userData'), LAUNCH_VERSION_FILE);
const launchRecordWriteFailure = (error: unknown) =>
  diagnostics?.write('launch-version-write-failed', {
    ...errorDiagnosticFields(error),
  });
/** Reports a profile file's read or write failure under `event`. */
const profileFileFailure =
  (event: string, details: Record<string, string> = {}) =>
  (stage: 'read' | 'write', error: unknown) =>
    diagnostics?.write(event, {
      ...details,
      stage,
      ...errorDiagnosticFields(error),
    });

// A second crashReporter.start() is a silent no-op and children inherit CHROME_CRASHPAD_PIPE_NAME, so after the Crashpad
// handler dies the watcher drops the dead pipe and later children fall back to Windows' own handler.
let stopCrashHandlerWatch: (() => void) | null = null;
function startCrashHandlerWatch(): void {
  if (boot.crashReporterStatus !== 'local' || stopCrashHandlerWatch) return;
  stopCrashHandlerWatch = watchCrashHandler({
    mainPid: process.pid,
    onEvent: (event) => {
      if (event.state === 'lost') {
        boot.crashReporterStatus = 'lost';
        console.error('EasyHub desktop crash handler is gone:', event);
      }
      diagnostics?.write(`crash-handler-${event.state}`, {
        ...event,
        ...(event.state === 'lost' ? { systemMemory: currentSystemMemory() } : {}),
      });
    },
  });
}

let diagnostics: DesktopDiagnostics | null = null;
// An uncaught exception is recorded and the app keeps running. With no listener Electron shows a modal error box that
// stops the main event loop until it is dismissed: the core's ping deadline passes and this window loses its host.
process.on('uncaughtException', (error) => {
  console.error('EasyHub desktop uncaught exception:', error);
  diagnostics?.write('uncaught-exception', { name: error.name, message: error.message, stack: error.stack });
});
const bootTimeline = createBootTimeline();
const writeBootDiagnostic = bootTimeline.write;
// Resolved at once for the instance that quits on the single-instance lock.
let loginShellEnvironmentReady: Promise<void> = Promise.resolve();

/** Where each connection's core listens (the same resolver its own link dials with), by connection id: a window's
 *  direct port to its core (core-port/relay.ts) opens with it. */
const coreEndpoints = new Map<string, () => Promise<WsEndpoint>>();
/** What this PC's core does before it serves, and a start that cannot succeed or is blocked: the windows waiting for their core
 *  port are told. The person's action past a block (`Try again` on its card) stops or releases the process it names. */
const bootReports = new BootReports({
  resolveBlock: ({ block, access }) => resolveCoreBlock(block, access as CoreBlockAccess),
});
// Main's own link gives up on a first start that failed; a core that serves later (a window's attempt, the recovery watch) starts it
// again, so what hangs on it (the host role, Browser and Computer Use, notifications, the updater) comes up without a restart.
bootReports.onServing(() => {
  if (!quitApproved && !quitAfterDispose) startDaemonService();
});
// While a failure is confirmed nothing launches the core, so a core that comes up some other way is noticed here and the parked windows attach.
watchRecovery({
  reports: bootReports,
  runtimeRoot: resolveRuntimeRoot(),
  readState: () => readCoreState(resolveRuntimeRoot()),
  ensureRoot: () => void ensurePrivateRuntimeRoot(resolveRuntimeRoot()),
  log: writeBootDiagnostic,
  watch: (directory, onChange, onEnd) => {
    const watcher = watchDirectory(directory, { persistent: false }, () => onChange());
    watcher.on('error', onEnd);
    watcher.on('close', onEnd);
    return watcher;
  },
});
/** The last initialize reply each connection's core gave main (window scope, limits). */
const coreInitialized = new Map<string, InitializeResponse>();
const connectionDependencies: DesktopConnectionDependencies = {
  // This PC's core reads the discovery file; a server's core is reached through its SSH tunnel. Both use the
  // header token and re-resolve on every dial.
  createProtocol: (connection) => {
    const linkLog = createLinkLog(writeBootDiagnostic, {
      link: 'main',
      owner: connection.kind === 'local' ? 'local' : 'ssh',
      ownerKey: connectionStorageKey(connection),
    });
    const resolve =
      connection.kind === 'local'
        ? resolveLocalCore({
            runtimeRoot: resolveRuntimeRoot(),
            bin: () => coreLaunchPath(app.isPackaged, process.resourcesPath),
            env: () => coreEnvironment(app.isPackaged, process.resourcesPath, app.getPath('userData')),
            environmentReady: () => loginShellEnvironmentReady,
            reports: bootReports,
            desktopConfirmationPipe: true,
            // An update shuts it before it stops the core and keeps it shut through the installer: a reconnecting link starts no core then.
            launches: coreLaunches,
            quitting: () => quitApproved || quitAfterDispose,
            retireLegacy: (discovery) => retireLegacyDaemon(discovery, { version: app.getVersion() }),
            onLaunched: (child) => {
              localCoreProcess = child;
              localCoreConfirmation = desktopConfirmationWriter(child);
              // A core of this app that stops answering is ended, and the next dial starts a replacement.
              coreWatcher ??= watchCore({
                readDiscovery: () => readCoreState(resolveRuntimeRoot()),
                ownedPid: () => localCoreProcess?.pid ?? null,
                log: (line: string) => console.error(line),
                // The one automatic kill of a core: why, in the diagnostics log beside the link lines.
                onEnding: (ending: Record<string, unknown>) => linkLog('core-ended-by-watch', ending),
              });
            },
          })
        : async () => {
            const record = serverWindows.get(connection.id);
            if (!record) throw new Error(`The server window "${connection.id}" is not open.`);
            return record.endpoint();
          };
    if (connection.kind === 'local') coreEndpoints.set(connection.id, resolve);
    // Only this PC's core separates this PC's defaults; Node recorded it for the local profile alone.
    const reportsDefaults = connection.kind === 'local';
    // Socket and link life-cycle lines of this connection's own (main-process) link to its core.
    return createProtocolConnection({
      log: linkLog,
      open: openCore({
        log: linkLog,
        resolve,
        version: app.getVersion(),
        capabilities: { approvalsInbox: true, host: HOST_CAPABILITIES },
        onInitialized: (reply) => {
          coreInitialized.set(connection.id, reply);
          if (reportsDefaults) reportDefaultsSeparation(reply, bootTimeline.defaultsSeparationFailed);
        },
      }),
    });
  },
  sessionOptions: () => ({
    userDataPath: app.getPath('userData'),
    packaged: app.isPackaged,
    resourcesPath: process.resourcesPath,
    appPath: app.getAppPath(),
    appVersion: app.getVersion(),
    rendererDir: app.isPackaged
      ? join(process.resourcesPath, 'app.asar.unpacked', 'out', 'renderer')
      : join(import.meta.dirname, '../renderer'),
  }),
  appVersion: app.getVersion(),
  operationHost: () => ({
    pcNotificationsSupported: () => Promise.resolve(Notification.isSupported()),
    readDisplayPreferences: () => readHostWindowDisplayPreferences(mainWindow, app.getLocale()),
  }),
  onDiagnostic: (connection, event, data) => {
    const entry =
      event === 'desktop-transport-error'
        ? {
            type: String(data.type || ''),
            detail: String(data.detail || '')
              .replace(/\s+/g, ' ')
              .trim()
              .slice(0, 500),
            generation: Number(data.generation) || 0,
          }
        : data;
    if (connection.kind === 'local') {
      // The daemon handshake starts before app.whenReady opens the sink: its
      // first phases (client import, discovery probe, spawn) are exactly the
      // ones a boot investigation needs, so they wait here and flush in order.
      writeBootDiagnostic(event, entry);
      console.error(`[easyhub] ${event}`, data);
      return;
    }
    diagnostics?.write(event, { ...entry, connection: 'ssh' });
    console.error(`[easyhub:${connection.name}] ${event}`, data);
  },
  onServiceReady: (connection, { generation }) => {
    if (connection.kind !== 'local') return;
    if (generation <= 1) {
      firstLocalAttachment.resolve();
      return;
    }
    diagnostics?.write('relay-redial-after-daemon-restart', { generation });
    void deferredServices.start();
  },
};
const connectionPool = new ConnectionPool<DesktopConnection>();
// webContents.id → connection id; every IPC call resolves its connection here.
const windowRoutes = new WindowRouteRegistry();
const ipcRouter = createConnectionIpcRouter({
  ipcMain,
  resolveSender: (sender) => resolveWindowConnection(windowRoutes, connectionPool, sender.id),
});
// Every window's renderer talks to its core directly: main opens the socket (headers, no Origin) and hands the window a
// MessagePort over it. A server window gets its server's core (`primary`) and this PC's (`pc`), both under its role.
const corePortRelay = new CorePortRelay({
  diagnostic: writeBootDiagnostic,
  bootReports,
  endpointFor: async (webContentsId, slot) => {
    const connectionId = windowRoutes.connectionIdFor(webContentsId);
    if (connectionId === undefined) {
      throw new ConnectionError('connection-route-missing', 'This window is not attached to a EasyHub connection.');
    }
    const endpoint = await serverWindows.endpointFor(connectionId, slot);
    return endpoint ? [endpoint] : [];
  },
  coreWindowScope: async () => {
    const scope = coreInitialized.get(LOCAL_CONNECTION_ID)?.capabilities?.windowScope;
    return typeof scope === 'number' && scope > 0 ? scope : null;
  },
});
const localConnection = createDesktopConnection(
  { id: LOCAL_CONNECTION_ID, kind: 'local', name: hostname() },
  { ...connectionDependencies, initialSnapshot: readDesktopModelBootstrapSnapshot }
);
connectionPool.add(localConnection);
/** This PC's daemon, for the features that exist once per machine (updater
 *  relay, tray, OS notifications, phone access, Computer Use, Browser Use,
 *  keep-awake). Window IPC never uses it directly: it resolves the sender's
 *  connection through the route registry. */
const localService = localConnection.client;
// File pages (project pages, granted files) and their owner revocations are served by the core page server; every
// window's local page IPC and the visualize html panes ask it through this client.
setCoreLocalPages(
  createCoreLocalPages(
    <T>(name: string, args: unknown[]) => localService.invokeDesktopOperation(name, args) as Promise<T>,
    // Large page files go to this PC's core as blobs (`blob/put`) on its own connection.
    localConnection.protocol
  )
);
// EASYHUB_SSH_TARGET (development and tests): the main window stays on this PC
// and a server window for that target opens beside it at startup.
const envSshTarget = process.env.EASYHUB_SSH_TARGET?.trim() ? process.env.EASYHUB_SSH_TARGET : null;
const connectionWindows = new Map<string, BrowserWindow>();
// The daemon handshake starts before app.whenReady, when the diagnostics sink
// does not exist yet; the first start is stamped here and written as soon as
// the sink opens, so the boot timeline keeps its daemon-service-start entry.
let daemonServiceStartedAt = 0;
let daemonServiceBootReported = false;
function reportDaemonServiceStart(): void {
  if (daemonServiceBootReported || !daemonServiceStartedAt || !diagnostics) return;
  daemonServiceBootReported = true;
  diagnostics.write('daemon-service-start', {
    totalMs: daemonServiceStartedAt - desktopProcessStartedAt,
  });
}
/** The start of this PC's link in flight or done: the boot, each window shown and a core that serves after a failed start all ask
 *  for it, and it runs (and is reported ready) once; a failed one is let go so the next ask starts it again. */
let daemonServiceStarting: Promise<void> | null = null;
function startDaemonService(): void {
  if (!daemonServiceStartedAt) daemonServiceStartedAt = Date.now();
  reportDaemonServiceStart();
  visualizeBridge.start();
  if (!daemonServiceStarting) {
    daemonServiceStarting = localConnection.start().then(
      () => {
        hostRole.claimNow();
        refreshCorePageOrigin();
        diagnostics?.write('daemon-service-ready', {
          totalMs: Date.now() - desktopProcessStartedAt,
        });
      },
      (error: unknown) => {
        daemonServiceStarting = null;
        diagnostics?.write('daemon-service-start-failed', {
          totalMs: Date.now() - desktopProcessStartedAt,
          errorName: error instanceof Error ? error.name : typeof error,
        });
        console.error('Failed to start the EasyHub daemon:', error);
      }
    );
  }
}
// Scheme privileges must be declared before the app is ready, otherwise the
// media lane cannot stream or answer Range requests.
registerMediaScheme();
const settingsStore = new DesktopSettingsStore(desktopSettingsPort(localConnection));
let mainWindow: BrowserWindow | null = null;
let browserHost: BrowserHost | null = null;
/** The always-on-top desktop pet (Settings → General → Desktop pet). */
let desktopPet: DesktopPet | null = null;
let browserHostDisposal: Promise<void> = Promise.resolve();
// Last-known Browser Use opt-in: the host is created with the window, which
// may happen before or after the initial settings read, so both sides apply.
let browserControlEnabled = false;
// Saved-login sign-in (default on), read by the host per command.
let browserAutoSignIn = true;
// Sites may ask to connect a HID device (default off), read per request.
let browserHidDevices = false;
// Site permission defaults and exceptions of the built-in browser, read per request.
let browserPermissionPolicy = defaultBrowserPermissionPolicy();
let computerHost: ComputerHost | null = null;
let computerUseOverlay: ComputerUseOverlay | null = null;
let computerControlEnabled = false;
// What every core connection's automation scopes follow: off revokes them at once (host/computer-scope.ts).
const computerSwitch = createComputerSwitch(false);
// The first application is the stored state at launch, not a user's toggle.
let computerControlApplied = false;
// Observation-only opt-in travels with the host the same way, so a toggle made
// before the window exists still reaches the bridge when it starts.
let computerObserveOnly = false;
// Each window's IPC registration, removed when it closes or the app quits.
const windowIpcDisposers = new Map<BrowserWindow, () => void>();
// Each window's in-app input reporter (Mixy's heartbeat idle rule), stopped
// when the window closes or the app quits.
const userInputReporters = new Set<UserInputReporter>();
let primaryWindowStarted = false;
const primaryActivation = createPrimaryWindowActivation(
  () => mainWindow,
  // A click on a notification after the window was closed for real (not hidden
  // to the tray) builds it again and then opens what the click named.
  () => {
    // Until the first window is up, the startup path builds it and flushes the click.
    if (!primaryWindowStarted || quitApproved || quitAfterDispose) return;
    void showConnectionWindow(localConnection)
      .then(() => primaryActivation.flush())
      .catch((error: unknown) => console.error('Failed to recreate the EasyHub desktop window:', error));
  }
);
function activatePrimaryWindow(): void {
  primaryActivation.activate();
}
// Native notifications stay referenced until clicked, closed or failed: the
// OS toast holds none, and a collected one never delivers its click.
const liveNotifications = new Set<unknown>();
// Agent `visualize` tool: shows produced artifacts in the session's side
// panel. Default-on built-in; the runtime gates the tool by its toggle, and
// the bridge runs for the app's lifetime.
let browserFeatureInstalled = false;
let hostRoleReady = false;
/** One diagnostics record for every failed visualize publish: change events and the claim-time snapshot. */
const reportVisualizePublishFailure = (target: 'host', error: unknown): void =>
  diagnostics?.write('visualize-publish-failed', {
    target,
    ...errorDiagnosticFields(error),
  });
const visualize = createDesktopVisualize({
  window: () => mainWindow,
  invokeDesktopOperation: (method, args) => localService.invokeDesktopOperation(method, args),
  browserAvailable: () => browserFeatureInstalled,
  watchBrowserTab: (sessionId, requestId) => browserHost?.watchNewTab(sessionId, requestId),
  // Paired remote clients: the core mirrors the tabs (`host/state/set{key:'visualize'}`, section `hostState`) and serves pane
  // bytes. The host role's publication queue is the only path: it slims and orders every publication; the host role
  // is built later.
  publishRemote: createVisualizePublisher<VisualizeHostEvent>({
    host: () => (hostRoleReady ? hostRole.host.publishVisualize : undefined),
    onFailure: reportVisualizePublishFailure,
  }),
  remoteViewing: async (sessionId) =>
    (await localService.invokeDesktopOperation('visualizeRemoteViewing', [sessionId])) === true,
  // Kept versions of visualize tabs: app data, never the project.
  versionsDirectory: join(app.getPath('userData'), 'visualize-versions'),
  // A chat card reopening a closed tab: the session's own working directory.
  sessionCwd: async (sessionId) =>
    (await localService.listSessions()).find((session) => session.id === sessionId)?.cwd || null,
  // A sub-agent's or room member's opens show in the conversation it works
  // for, by the same rules as its approvals.
  ownerSessionId: (sessionId) => approvalSurfaceSessionId(sessionId, approvalSources),
});
const visualizeBridge = new VisualizeBridgeServer<object>({
  dataDirectory: bridgeDiscoveryDirectory,
  execute: (command) => visualize.execute(command),
});
// File and visualize pages come from the core page server: its origin is read once the core is up and again after each
// reconnect (a restarted core listens on a new port), which also sends the page revokes a lost link left queued.
function refreshCorePageOrigin(): void {
  void coreLocalPages()
    .refresh()
    .catch((error: unknown) => console.error('core page server origin read failed:', error));
}
// Keep-awake spans the app lifetime, not one window: agents keep working
// while the window is closed on macOS and through renderer reloads.
const awakeService = new AgentAwakeService(powerSaveBlocker);
let turnAttention: TurnAttention | null = null;
let unsubscribeAwake: (() => void) | null = null;
let unsubscribeServiceSettings: (() => void) | null = null;
let unsubscribeTakeovers: (() => void) | null = null;
let unsubscribeUpdaterRelay: (() => void) | null = null;
let unsubscribeCoreObservers: (() => void) | null = null;
const pcNotificationView = createPcNotificationView({ snapshot: () => localProtocol.snapshot() });
let notificationVolume = NOTIFICATION_VOLUME_DEFAULT;
let macNotificationPanel: MacNotificationPanelManager | null = null;
void primeMacCodeSignature({ platform: process.platform, isPackaged: app.isPackaged, execPath: process.execPath });
const useMacNotificationPanel = (): boolean =>
  isUnsignedMacApp({ platform: process.platform, isPackaged: app.isPackaged });
const getMacNotificationPanel = (): MacNotificationPanelManager | null => {
  if (!useMacNotificationPanel()) return null;
  macNotificationPanel ??= createElectronMacNotificationPanel({ translate: (key) => nativeT(key) });
  return macNotificationPanel;
};
const playNotificationSound = async (volume?: number, options?: { ok?: boolean }): Promise<string> => {
  const effectiveVolume = typeof volume === 'number' ? volume : notificationVolume;
  if (effectiveVolume === 0) return 'suppressed:volume-muted';
  if (useMacNotificationPanel()) {
    const panel = getMacNotificationPanel();
    return panel
      ? panel.playChime({ volume: effectiveVolume, ...(options?.ok !== undefined ? { ok: options.ok } : {}) })
      : 'unsupported';
  }
  if (process.platform !== 'win32') return 'unsupported';
  return playWindowsNotificationSound(
    scaledNotificationSound(
      notificationSoundPath({
        packaged: app.isPackaged,
        resourcesPath: process.resourcesPath,
        appPath: app.getAppPath(),
      }),
      effectiveVolume,
      join(app.getPath('userData'), 'notification-sounds')
    ),
    false,
    desktopBrand.appId
  );
};
/** An attachment-only session title (`[Image]` …) in this PC's UI language. */
const nativeSessionTitleLabels = () => ({ image: nativeT('Image'), video: nativeT('Video'), file: nativeT('File') });
// A Browser Use approval raised while EasyHub is in the background: the card is
// in the app; this notification (same toggle and look as turn notifications)
// only points to it and opens the asking bot's chat when clicked.
let latestSessions: readonly DesktopSessionSummary[] = [];
// A sub-agent asks as its root bot and its notification opens the top-level chat.
let latestAgentPool: readonly DesktopAgentPoolRow[] = [];
const approvalSources = { sessions: () => latestSessions, agentPool: () => latestAgentPool };
/** A session's conversation for the notification decision, from the roster. */
const notificationConversation = (sessionId: string): NotificationConversation =>
  notificationConversationOf(latestSessions.find((session) => session.id === sessionId) ?? { id: sessionId });
configureBrowserApprovalHooks({
  localService,
  approvalSources,
  nativeSessionTitleLabels,
  getHostRole: () => hostRole,
  pcNotificationView,
  notificationConversation,
  getDiagnostics: () => diagnostics,
  trayIconPath,
  liveNotifications,
  playNotificationSound,
  getMacNotificationPanel,
  useMacNotificationPanel,
});
let unsubscribeSessionSources: (() => void) | null = null;
const applyDesktopSettings = (settings: DesktopSettings): void => {
  awakeService.setEnabled(settings.keepAwake !== false);
  notificationVolume = settings.notificationVolume;
  runInBackground = settings.runInBackground !== false;
  tray.sync();
  applyComputerControlSetting(settings.computerControl === true);
  applyComputerObserveOnlySetting(settings.computerObserveOnly === true);
  browserControlEnabled = settings.browserControl === true;
  browserFeatureInstalled = settings.browserInstalled !== false;
  browserHost?.setBridgeEnabled(browserControlEnabled);
  browserAutoSignIn = settings.browserAutoSignIn !== false;
  browserHidDevices = settings.browserHidDevices === true;
  browserPermissionPolicy = settings.browserPermissions;
};
// Computer use is opt-in and high risk, so the bridge (and thus the agent
// `computer` tool) exists only while the setting is on. Toggling it starts or
// tears down the host live.
function applyComputerControlSetting(enabled: boolean): void {
  // macOS withholds input and the accessibility tree until Accessibility is granted, and other windows' pixels until Screen
  // Recording is; ask only when Computer Use is turned on, not on every settings re-apply.
  if (enabled && !computerControlEnabled && computerControlApplied) requestComputerPermissions();
  computerControlApplied = true;
  computerControlEnabled = enabled;
  // First, so that no host/computer/* effect commits once the setting went off, whatever the bridge's stop is still doing.
  computerSwitch.set(enabled);
  applyComputerBridge();
  // GNOME window control comes from EasyHub's own shell extension: the core keeps it in place and enabled exactly while
  // Computer Use is on (s3-15).
  computerHost?.setBridgeEnabled(computerControlEnabled);
}
let computerBridge: ReturnType<typeof createComputerBridge> | null = null;
function applyComputerBridge(): void {
  if (!computerBridge) return;
  if (computerControlEnabled) computerBridge.startBridge();
  else
    void computerBridge
      .stopBridge()
      .catch((error: unknown) => diagnostics?.write('computer-bridge-stop-failed', { error: String(error) }));
}
// Observation only: the bridge keeps serving reads while every input action is
// refused by the host, so a running agent turn is narrowed the moment it flips.
function applyComputerObserveOnlySetting(enabled: boolean): void {
  computerObserveOnly = enabled;
  computerHost?.setObserveOnly(computerObserveOnly);
}
const browserLogin = createBrowserLoginPopup({
  parent: () => mainWindow,
  session: () => browserHost?.ensurePartitionSession() ?? session.fromPartition(BROWSER_PARTITION),
  urlPolicy: browserUrlPolicyFromEnvironment({ remote: false }),
  ready: (sessionId, id) => takeoverGate.ready(sessionId, id),
  settle: (sessionId, id) =>
    localService.resolveToolApprovalForSession(sessionId, id, { approved: true, response: 'done' }),
  afterSignIn: (sessionId, id) => browserHost?.reloadAfterSignIn(sessionId, id),
});
takeoverGate.onExpire((sessionId, id) => {
  browserHost?.endTakeoverPage(sessionId, '');
  return localService.resolveToolApprovalForSession(sessionId, id, {
    approved: false,
    reason: TAKEOVER_EXPIRED_REASON,
  });
});
const takeoverCapture = {
  capture: (sessionId: string, id: string, tab: string) => browserHost?.captureTakeoverPage(sessionId, id, tab),
  decline: (sessionId: string, id: string, reason: string) =>
    localService.resolveToolApprovalForSession(sessionId, id, { approved: false, reason }),
  report: (event: string, details: Record<string, unknown>) => {
    diagnostics?.write(event, details);
    console.error(`[easyhub-takeover] ${event}`, details);
  },
};
const onTakeoverState = createTakeoverStateHandler({
  gate: takeoverGate,
  login: browserLogin,
  loginOf: loginTakeoverOf,
  browser: () => browserHost,
  capture: (sessionId, id, tab) => captureTakeoverOrDecline(takeoverCapture, sessionId, id, tab),
});
unsubscribeTakeovers = localService.subscribeSessionStates(onTakeoverState);
unsubscribeServiceSettings = localService.subscribeDesktopEvents(({ name, value }) => {
  if (name === 'desktop-settings-changed' && value && typeof value === 'object') {
    applyDesktopSettings(value as DesktopSettings);
  }
});
// This PC's host role on its protocol connection: the in-app browser, OS toasts, the system proxy, power and
// updater reports (DS §12). The computer pill follows the core's `computer` section.
const localProtocol = localConnection.protocol;
if (!localProtocol) throw new Error("This PC's connection has no protocol link.");
// The loopback computer bridge (other tools on this PC reach Computer Use through it): every command goes to the core's
// computer/bridge/run, a dropped caller or a stop to computer/bridge/abort, so the bridge and the agent tool share the
// core's helper pool, foreground lane and user-control hold. It listens only while Computer Use is on.
computerBridge = createComputerBridge({
  dataDirectory: bridgeDiscoveryDirectory,
  isBridgeWanted: () => computerControlEnabled,
  isDisposed: () => quitApproved || quitAfterDispose,
  diagnose: (event, data) => diagnostics?.write(event, data),
  callCore: (method, params) => localProtocol.call(method, params),
  attachOwner: async (ownerId, pid) =>
    computerHost && computerControlEnabled ? bindSavedLoginOwner(computerHost.readProcessFate, ownerId, pid) : null,
});
applyComputerBridge();
onProtocolAttached(localProtocol, refreshCorePageOrigin);
if (holdsSingleInstanceLock && bundledNativeToolKinds.length > 0) {
  void localProtocol
    .call('desktop/nativeToolCache/gc', { bundledKinds: bundledNativeToolKinds })
    .then((result) => {
      for (const { kind, error } of (result as { failed: Array<{ kind: string; error: string }> }).failed) {
        console.warn(`Could not remove superseded ${kind} runtime cache:`, error);
      }
    })
    .catch((error: unknown) => console.warn('Could not remove the superseded runtime caches:', error));
}
// This PC's core adopts the Electron profile's moved files once (local core only: a server's core is not this PC's profile).
onProtocolAttached(localProtocol, () => {
  void adoptProfileIfBehind(localProtocol, app.getPath('userData'));
});

const serverWindowTokens = new WeakMap<BrowserWindow, string>();
const closingByCore = new WeakSet<BrowserWindow>();
const focusConnectionWindow = createFocusConnectionWindow({
  connectionWindows,
  connectionPool,
  localConnection,
  showConnectionWindow: (connection) => showConnectionWindow(connection),
});
const hostRole = createAppHostRole({
  localProtocol,
  desktopUserData,
  coreInitialized,
  connectionWindows,
  serverWindowTokens,
  closingByCore,
  getServerWindows: () => serverWindows,
  visualize,
  computerSwitch,
  reportVisualizePublishFailure,
  trayIconPath,
  playNotificationSound,
  getMacNotificationPanel,
  useMacNotificationPanel,
  activatePrimary: (threadId) => primaryActivation.activate(threadId),
  focusConnectionWindow,
  getBrowserHost: () => browserHost,
  getComputerHost: () => computerHost,
  getComputerControlEnabled: () => computerControlEnabled,
  getDesktopPet: () => desktopPet,
  getDiagnostics: () => diagnostics,
});
hostRoleReady = true;

const publishWindowFocus = createWindowFocusPublisher(() => hostRole, connectionWindows);
wireLocalProtocolEvents({
  localProtocol,
  publishWindowFocus,
  getMainWindow: () => mainWindow,
  getBrowserHost: () => browserHost,
  visualize,
  onTakeoverState,
  getDiagnostics: () => diagnostics,
});

// Paired browsers show this machine's updater, so its state travels to the core.
unsubscribeUpdaterRelay = desktopUpdater.subscribe((state) => hostRole.host.reports.updateState(state));
// The core's settings changes main applies itself, and a deleted thread's browser session released.
unsubscribeCoreObservers = observeCoreForMain({
  connection: localProtocol,
  applyDesktopSettings,
  releaseBrowserSession: (sessionId) => browserHost?.releaseSession(sessionId),
  forgetSuspendedBrowserSession: (sessionId) => browserHost?.forgetSuspendedSession(sessionId),
});

let quitAfterDispose = false;
// Last-known runInBackground setting; the window's close listener reads it live.
let runInBackground = true;
// A quit is under way (any quit entry, relaunch, failed start, OS session
// end): windows close for real instead of hiding to the tray.
let quitApproved = false;
/** Each window's reload of its interface on the user's request (the hang prompt, the tray). */
const interfaceReloads = new WeakMap<BrowserWindow, () => void>();
const backgroundWindow = createBackgroundWindow({
  enabled: () => runInBackground,
  quitting: () => quitApproved || quitAfterDispose,
});
const tray = createTrayController({
  isQuitApproved: () => quitApproved,
  activatePrimaryWindow,
  getMainWindow: () => mainWindow,
  interfaceReloads,
  getDiagnostics: () => diagnostics,
  noteQuitCause,
});

/** The whole quit teardown's bound: the dispose (4 s), the core's stop request and exit wait (5 s), and margin. */
const DESKTOP_QUIT_TEARDOWN_TIMEOUT_MS = 15_000;
// Bounds persist per connection: each open window's writer, and the final
// flushes of the ones already closed.
const windowStates = new Map<BrowserWindow, ReturnType<typeof persistWindowState>>();
let windowStateFlush: Promise<void> = Promise.resolve();
let diagnosticsMemoryTimer: NodeJS.Timeout | null = null;
let idleReclaim: IdleReclaim | null = null;
const eventLoopMonitor = createEventLoopMonitor(() => diagnostics);
// The first successful attachment to the local core, whenever it happens: a first connection that failed is opened again by
// the next call, and what waits for "the core is up" (deferred services, the updater) must still run after that attachment.
const firstLocalAttachment = (() => {
  let resolve!: () => void;
  const promise = new Promise<void>((done) => {
    resolve = done;
  });
  return { promise, resolve };
})();

const handleGpuChildCrash = createGpuCrashHandler({
  softwareRenderingThisLaunch,
  gpuFallbackEnvironment,
  isQuitting: () => quitAfterDispose,
  getMainWindow: () => mainWindow,
  getDiagnostics: () => diagnostics,
  noteQuitCause,
  approveQuit: () => {
    quitApproved = true;
  },
});

const installDesktopMenu = (): void => installDesktopAppMenu(localService, () => mainWindow);

/** The one secure-desktop installer (its single in-flight latch covers the
 *  phone's requests and PC access alike). */
let sharedSecureDesktopInstaller: SecureDesktopInstaller | null = null;
function secureDesktopInstaller(): SecureDesktopInstaller {
  sharedSecureDesktopInstaller ??= secureDesktopInstallerFor({
    isPackaged: app.isPackaged,
    platform: process.platform,
    resourcesPath: process.resourcesPath,
    cwd: process.cwd(),
    programData: process.env.ProgramData,
  });
  return sharedSecureDesktopInstaller;
}

/** Whether the Windows account running this app is an administrator. */
const accountIsAdmin = createAccountAdminCheck();

/** Windows "PC access" (main/pc-access.ts): the readiness row's install and
 *  enroll, the delegated enroll of a delivered key, and the revoke on unpair. */
let pcAccess: PcAccess | null = null;
function windowsPcAccess(): PcAccess | null {
  if (process.platform !== 'win32') return null;
  pcAccess ??= createPcAccess({
    installer: secureDesktopInstaller(),
    pending: pendingRevokesFile(join(app.getPath('userData'), 'pc-access-revokes.json')),
    keys: async () =>
      (await localService.invokeDesktopOperation('remoteAccessControllerKeys', [])) as RemoteControllerKeyRecord[],
    owed: async () =>
      (await localService.invokeDesktopOperation('remoteAccessOwedControllerKeys', [])) as RemoteControllerKeysOwed,
    settleOwed: async (keys, unknown) => {
      await localService.invokeDesktopOperation('remoteAccessSettleOwedControllerKeys', [keys, unknown]);
    },
  });
  return pcAccess;
}

// Hosts saved for "Connect to another PC" live for the whole app, not one
// window: closing and reopening the main window keeps their windows.
/** Brings this PC's window to the front on Settings → Connection. */
function showLocalConnectionSettings(): void {
  if (!mainWindow || mainWindow.isDestroyed()) return;
  if (mainWindow.isMinimized()) mainWindow.restore();
  mainWindow.show();
  mainWindow.focus();
  mainWindow.webContents.send(DESKTOP_IPC.showConnectionSettings);
}
const remoteHostsHandle = createRemoteHostsController(
  localProtocol,
  join(import.meta.dirname, '../preload/remote-window.js'),
  showLocalConnectionSettings
);

/** The core process this app started (none while it runs on one it found). */
let localCoreProcess: CoreProcess | null = null;
let localCoreConfirmation: (() => Promise<void>) | undefined;
let coreWatcher: { stop(): void } | null = null;

/** The core this app started is told to stop with its running work aborted (the app has left it, so nobody could confirm an
 *  abort), then waited for: the app's exit would end it, and the PostgreSQL it runs, at once and without an exit hook. */
async function stopLocalCore(): Promise<void> {
  coreWatcher?.stop();
  const core = localCoreProcess;
  await stopCoreForQuit({
    request: (timeoutMs) =>
      requestCoreStop({
        child: core,
        bin: coreBinaryPath(app.isPackaged, process.resourcesPath),
        runtimeRoot: resolveRuntimeRoot(),
        env: coreEnvironment(app.isPackaged, process.resourcesPath, app.getPath('userData')),
        timeoutMs,
      }),
    exit: (remainingMs) => coreExit(core, remainingMs),
    record: async (outcome) => {
      diagnostics?.write('desktop-daemon-stop', { pid: core?.pid ?? null, ...outcome });
      await diagnostics?.flush();
      if (!outcome.exited) {
        console.error(`The EasyHub core did not stop within ${outcome.timeoutMs}ms of the quit; it is ended now.`);
        await forceEndCore(core);
      }
    },
  });
}

// Set once the app is ready; every renderer session uses the same policy.
let rendererBootScriptHash: string | null = null;
const installRendererSessionPolicy = createRendererSessionPolicyInstaller({
  windowRoutes,
  buildCspHeader: (development) => {
    // Visualize panes frame pages of the core's loopback page server (tokenized leases). Its port is picked when the
    // core starts, which is after this document and its policy are loaded, and again each time the core restarts, so
    // the policy names the loopback host, not one port. No other http host may be framed.
    const frameSrc = `frame-src 'self' blob: ${MEDIA_SCHEME}: http://127.0.0.1:*`;
    const policy = development
      ? `default-src 'self'; script-src 'self' 'unsafe-eval' 'unsafe-inline'; connect-src 'self' ${MEDIA_SCHEME}: ws://127.0.0.1:* ws://localhost:*; img-src 'self' data: blob: ${MEDIA_SCHEME}: https://github.com https://avatars.githubusercontent.com; media-src 'self' data: blob: ${MEDIA_SCHEME}:; ${frameSrc}; style-src 'self' 'unsafe-inline'; font-src 'self' data:`
      : `default-src 'self'; script-src 'self'; connect-src 'self' ${MEDIA_SCHEME}:; img-src 'self' data: blob: ${MEDIA_SCHEME}: https://github.com https://avatars.githubusercontent.com; media-src 'self' data: blob: ${MEDIA_SCHEME}:; ${frameSrc}; style-src 'self' 'unsafe-inline'; font-src 'self' data:; object-src 'none'; base-uri 'none'; frame-ancestors 'none'`;
    return development ? policy : withInlineBootScript(policy, rendererBootScriptHash);
  },
  getDiagnostics: () => diagnostics,
});

const localWindowFeatureContext: LocalWindowFeatureContext = {
  mainDir: import.meta.dirname,
  desktopUserData,
  localProtocol,
  localService,
  hostRole,
  visualize,
  browserLogin,
  settingsStore,
  backgroundWindow,
  accountIsAdmin,
  secureDesktopInstaller,
  windowsPcAccess,
  pcNotificationView,
  notificationConversation,
  reclaimRendererMemory: (window) => reclaimRendererMemory(window, windowRoutes, () => diagnostics),
  getDiagnostics: () => diagnostics,
  getDesktopPet: () => desktopPet,
  getBrowserControlEnabled: () => browserControlEnabled,
  getBrowserAutoSignIn: () => browserAutoSignIn,
  getBrowserHidDevices: () => browserHidDevices,
  getBrowserPermissionPolicy: () => browserPermissionPolicy,
  setBrowserPermissionPolicy: (policy) => {
    browserPermissionPolicy = policy;
  },
  getComputerControlEnabled: () => computerControlEnabled,
  getComputerObserveOnly: () => computerObserveOnly,
  getComputerHost: () => computerHost,
  setComputerHost: (host) => {
    computerHost = host;
  },
  getComputerUseOverlay: () => computerUseOverlay,
  setComputerUseOverlay: (overlay) => {
    computerUseOverlay = overlay;
  },
  getBrowserHost: () => browserHost,
  setBrowserHost: (host) => {
    browserHost = host;
  },
  appendBrowserHostDisposal: (disposal) => {
    browserHostDisposal = Promise.all([browserHostDisposal, disposal]).then(() => undefined);
  },
  setMainWindow: (window) => {
    mainWindow = window;
  },
  setTurnAttention: (attention) => {
    turnAttention = attention;
  },
  getTurnAttention: () => turnAttention,
  getIdleReclaim: () => idleReclaim,
  setIdleReclaim: (reclaim) => {
    idleReclaim = reclaim;
  },
};

/** Opens the connection's window, or brings back the one already open (or
 *  still being created): one connection never gets two windows. */
const showConnectionWindow = createConnectionWindowOpener<DesktopConnection, BrowserWindow>({
  find: (connectionId) => {
    const window = connectionWindows.get(connectionId);
    return window && !window.isDestroyed() ? window : null;
  },
  focus: (window) => {
    if (window.isMinimized()) window.restore();
    window.show();
    window.focus();
  },
  create: (connection) => createWindow(connection),
});

/** The server windows the core asked for (`host/window/open`): one record each (its endpoint is asked of this PC's core), and
 *  for as long as the window lives this process's service connection to that server's core (the window's desktop
 *  operations, terminals, uploads and previews). The ssh session, the tunnel and the link are the core's. */
const serverHostSettings = createServerHostSettings(localProtocol);
const serverConnections = createServerConnections<DesktopConnection>({
  pool: connectionPool,
  create: (record) =>
    createDesktopConnection({ id: record.id, kind: record.kind, name: record.name }, connectionDependencies),
  detached: (id) => coreInitialized.delete(id),
});
const serverWindows = createServerWindows({
  core: localProtocol,
  showWindow: async (record) => {
    // The window's quota rules read the saved server as it is now.
    await serverHostSettings.refresh().catch(() => undefined);
    const existing = connectionPool.get(record.id);
    const connection = await serverConnections.attach(record);
    try {
      await showConnectionWindow(connection);
    } catch (error) {
      if (!existing && connectionPool.get(record.id) === connection) {
        await serverConnections.detach(record.id).catch(() => undefined);
      }
      throw error;
    }
  },
  localEndpoint: async () => {
    const resolve = coreEndpoints.get(LOCAL_CONNECTION_ID);
    if (!resolve) throw new Error('This PC has no core link.');
    const { url, token } = await resolve();
    return { url, token };
  },
});
// The saved hosts changed in another window or on the core: every window is told, and the settings the quota rules read are read again.
const stopHostListsFeed = holdsSingleInstanceLock
  ? watchHostListsFeed(
      localProtocol,
      () => {
        notifyHostListsChanged();
        void serverHostSettings.refresh().catch(() => undefined);
      },
      (message) => console.error(`[easyhub] ${message}`)
    )
  : () => undefined;

const disposeDesktopResources = createDesktopResourceDisposer({
  hostRole,
  eventLoopMonitor,
  awakeService,
  browserLogin,
  visualizeBridge,
  visualize,
  serverConnections,
  stopHostListsFeed,
  corePortRelay,
  localConnection,
  windowStates,
  getWindowStateFlush: () => windowStateFlush,
  getBrowserHostDisposal: () => browserHostDisposal,
  getDiagnostics: () => diagnostics,
  getBrowserHost: () => browserHost,
  getComputerHost: () => computerHost,
  clearDiagnosticsMemoryTimer: () => {
    if (diagnosticsMemoryTimer) {
      clearInterval(diagnosticsMemoryTimer);
      diagnosticsMemoryTimer = null;
    }
  },
  disposeIdleReclaim: () => {
    idleReclaim?.dispose();
    idleReclaim = null;
  },
  disposeSubscriptions: () => {
    unsubscribeAwake?.();
    unsubscribeAwake = null;
    unsubscribeSessionSources?.();
    unsubscribeSessionSources = null;
    unsubscribeServiceSettings?.();
    unsubscribeServiceSettings = null;
    unsubscribeTakeovers?.();
    unsubscribeTakeovers = null;
    unsubscribeUpdaterRelay?.();
    unsubscribeUpdaterRelay = null;
    unsubscribeCoreObservers?.();
    unsubscribeCoreObservers = null;
  },
  disposeComputerUseOverlay: () => {
    computerUseOverlay?.dispose();
    computerUseOverlay = null;
  },
  disposeDesktopPet: () => {
    desktopPet?.dispose();
    desktopPet = null;
  },
  disposeMacNotificationPanel: () => {
    macNotificationPanel?.dispose();
    macNotificationPanel = null;
  },
});

const deferredServices = createDeferredServicesController({
  localConnection,
  localProtocol,
  firstLocalAttachment: firstLocalAttachment.promise,
  getDiagnostics: () => diagnostics,
  disposeDesktopResources,
  stopLocalCore,
  markQuitAfterDispose: () => {
    quitAfterDispose = true;
  },
});

// Windows vanish the moment a quit begins; detach, daemon stop and the
// PostgreSQL behind it finish in this still-running main process afterwards.
const detachedWindows = new DetachedWindowManager({
  screen,
  getAllWindows: () => BrowserWindow.getAllWindows(),
  createWindow: (spec, clampedBounds) =>
    new BrowserWindow({
      ...DESKTOP_WINDOW_OPTIONS,
      ...initialTitleBarWindowOverrides(),
      ...clampedBounds,
      title: spec.title ?? `EasyHub — ${spec.kind}`,
    }),
  onError: (event, error) =>
    diagnostics?.write(event, {
      ...errorDiagnosticFields(error),
    }),
});

const quitSequence = createDesktopQuitSequence({
  windows: () => BrowserWindow.getAllWindows(),
  quitFileWatch: {
    stop: () => {
      quitFileWatcher?.stop();
      quitFileWatcher = null;
    },
  },
  teardown: async () => {
    detachedWindows.disposeAll();
    disposeSharedImageWorker();
    for (const removeWindowIpc of windowIpcDisposers.values()) removeWindowIpc();
    windowIpcDisposers.clear();
    await disposeDesktopResources();
    await stopLocalCore();
  },
  // A teardown step that never settles (a detach or a stop waiting on a hung core) must not keep the quitting app, its core and
  // the single-instance lock alive: the next launch would wait on them behind a black window.
  teardownTimeoutMs: DESKTOP_QUIT_TEARDOWN_TIMEOUT_MS,
  onTeardownTimeout: async () => {
    diagnostics?.write('desktop-quit-teardown-timeout', {
      timeoutMs: DESKTOP_QUIT_TEARDOWN_TIMEOUT_MS,
      corePid: localCoreProcess?.pid ?? null,
    });
    await forceEndCore(localCoreProcess);
  },
  exit: () => {
    quitAfterDispose = true;
    app.quit();
  },
  relaunch: () => app.relaunch(),
  onError: (error) => console.error('EasyHub desktop quit step failed:', error),
});

const windowSetupContext: WindowSetupContext = {
  windowRoutes,
  connectionWindows,
  ipcRouter,
  corePortRelay,
  localProtocol,
  localService,
  hostRole,
  browserLogin,
  visualize,
  serverHostSettings,
  serverWindows,
  serverConnections,
  serverWindowTokens,
  closingByCore,
  userInputReporters,
  windowStates,
  windowIpcDisposers,
  interfaceReloads,
  localWindowFeatureContext,
  remoteHostsHandle,
  profileFileFailure,
  launchVersionPath,
  launchRecordWriteFailure,
  getLaunchFollowsUpdate: () => launchFollowsUpdate,
  getLocalCoreConfirmation: () => localCoreConfirmation,
  playNotificationSound,
  useMacNotificationPanel,
  desktopWindowHeldHidden,
  writeBootDiagnostic,
  publishWindowFocus,
  installDesktopMenu,
  relabelTray: () => tray.relabel(),
  startDaemonService,
  scheduleDeferredDesktopServices: (window) => deferredServices.schedule(window),
  appendWindowStateFlush: (flush) => {
    windowStateFlush = Promise.all([windowStateFlush, flush]).then(
      () => undefined,
      (error: unknown) => {
        console.error('Failed to flush desktop window state:', error);
      }
    );
  },
  noteQuitCause,
  approveQuit: () => {
    quitApproved = true;
  },
  isQuitApproved: () => quitApproved,
  isQuitAfterDispose: () => quitAfterDispose,
  getDiagnostics: () => diagnostics,
  getCrashReporterStatus: () => boot.crashReporterStatus,
};

async function createWindow(connection: DesktopConnection): Promise<void> {
  const local = connection.kind === 'local';
  // The main window measures against process start; a server window opens later.
  const startupStartedAt = local ? desktopProcessStartedAt : Date.now();
  const { developmentUrl, packagedRendererPath, rendererUrl, brandIconPath, isAllowedNavigation } =
    resolveRendererTarget(import.meta.dirname);

  const statePath = connectionWindowStatePath(connection);
  const savedState = await readWindowState(statePath, screen.getAllDisplays());
  diagnostics?.write('window-state-ready', {
    totalMs: Date.now() - startupStartedAt,
  });
  configureTitleBarThemePersistence(join(app.getPath('userData'), 'desktop-titlebar-theme'));
  // Once per process: a later window must still know this launch was an update.
  launchFollowsUpdate ??= recordLaunchVersion(
    launchVersionPath(),
    app.getVersion(),
    process.argv,
    launchRecordWriteFailure
  );
  const partition = connectionPartition(connection);
  if (partition) installRendererSessionPolicy(session.fromPartition(partition));
  const afterUpdate = await launchFollowsUpdate;
  const window = new BrowserWindow({
    ...DESKTOP_WINDOW_OPTIONS,
    ...initialTitleBarWindowOverrides(),
    ...clampBoundsToWorkArea(
      savedState?.bounds ?? { width: DESKTOP_WINDOW_OPTIONS.width, height: DESKTOP_WINDOW_OPTIONS.height },
      (savedState ? screen.getDisplayMatching(savedState.bounds) : screen.getPrimaryDisplay()).workArea
    ),
    ...(brandIconPath ? { icon: brandIconPath } : {}),
    webPreferences: {
      ...DESKTOP_WINDOW_OPTIONS.webPreferences,
      ...(partition ? { partition } : {}),
      // The browser pane (the only <webview> user) exists in this PC's
      // window only; a server window cannot attach one at all. Voice input
      // keeps `media`: dictation records here and the server transcribes.
      ...(connection.kind === 'ssh' ? { webviewTag: false } : {}),
      preload: join(import.meta.dirname, '../preload/index.js'),
      additionalArguments: [
        `--easyhub-boot-id=${desktopBootId}`,
        `--easyhub-process-started-at=${desktopProcessStartedAt}`,
        ...(desktopBootScenario ? [`--easyhub-boot-scenario=${desktopBootScenario}`] : []),
        ...(afterUpdate ? ['--easyhub-after-update=1'] : []),
        // The window's identity: the title bar names the server it drives.
        `--easyhub-connection-id=${encodeURIComponent(connection.id)}`,
        `--easyhub-connection-kind=${connection.kind}`,
        `--easyhub-connection-name=${encodeURIComponent(connection.name)}`,
      ],
    },
  });
  if (savedState?.maximized) window.maximize();
  const windowState = persistWindowState(window, statePath);
  await wireCreatedWindow(windowSetupContext, {
    window,
    connection,
    local,
    startupStartedAt,
    windowState,
    developmentUrl,
    packagedRendererPath,
    rendererUrl,
    isAllowedNavigation,
  });
}

/** The desktop pet window: frameless, transparent, always on top, off the
 *  taskbar, shown without taking focus; it loads
 *  desktop-pet.html with its own narrow preload. */
function createDesktopPetController(): DesktopPet {
  const { developmentUrl, rendererUrl } = resolveRendererTarget(import.meta.dirname);
  return createDesktopPet({
    call: (method, params) => localProtocol.call(method, params),
    reportError: (what, error) =>
      diagnostics?.write('desktop-pet-core-failed', {
        what,
        message: error instanceof Error ? error.message : String(error),
      }),
    screen,
    createWindow: (bounds, layer) => {
      const window = new BrowserWindow({
        ...bounds,
        // Its layer is fixed here (desktop-pet-window.ts createWindow).
        ...(layer.parent ? { parent: layer.parent as unknown as BrowserWindow } : {}),
        alwaysOnTop: layer.alwaysOnTop,
        show: false,
        frame: false,
        transparent: true,
        backgroundColor: '#00000000',
        hasShadow: false,
        // No native resize border to flash around the transparent window.
        thickFrame: false,
        // Windows 11 rounds a frameless window and draws its 1px system
        // border: a light rounded box around the transparent pet window.
        roundedCorners: false,
        resizable: false,
        minimizable: false,
        maximizable: false,
        fullscreenable: false,
        skipTaskbar: true,
        // Activatable from the start (shown inactive, focused only on a
        // click): a window made unfocusable and switched with setFocusable
        // left the IME composing outside its quick message.
        title: 'EasyHub bot overlay',
        webPreferences: {
          preload: join(import.meta.dirname, '../preload/desktop-pet.js'),
          contextIsolation: true,
          sandbox: true,
          nodeIntegration: false,
          backgroundThrottling: false,
        },
      });
      tagRendererSurface(window, 'desktop-pet');
      window.webContents.setWindowOpenHandler(() => ({ action: 'deny' }));
      window.webContents.on('will-navigate', (event) => event.preventDefault());
      return window as unknown as PetWindow;
    },
    load: async (window) => {
      const target = window as unknown as BrowserWindow;
      if (developmentUrl) await target.loadURL(new URL('desktop-pet.html', rendererUrl).href);
      else await target.loadFile(join(import.meta.dirname, '../renderer/desktop-pet.html'));
    },
    // The composer's own route: the followed session's submitToSession.
    submit: async (sessionId, text) =>
      (await localService.submitToSession(sessionId, text, { submittedAt: Date.now() })) === true,
    // The approval card's own answer path (ipc-sessions.ts).
    decideApproval: (sessionId, id, decision) =>
      localService.resolveToolApprovalForSession(sessionId, id, { ...decision, device: hostDeviceName() }),
    openApp: (sessionId) => {
      if (!mainWindow || mainWindow.isDestroyed()) {
        void showConnectionWindow(localConnection).catch(() => {});
        return;
      }
      if (!sessionId || !openDesktopNotificationSession(mainWindow, sessionId)) activateDesktopWindow(mainWindow);
    },
    // The shared read cursor the app advances when the chat is viewed: the
    // catalog push that follows clears the session's unread mark there.
    markRead: (sessionId) => {
      void (async () => {
        const row = (await localService.listSessions()).find((session) => session.id === sessionId);
        if (row) await localService.markSessionRead(sessionId, Math.max(0, Number(row.messageCount) || 0), true);
      })().catch(() => {});
    },
    copyText: (text) => clipboard.writeText(text),
    avatarImage: async (agentId) =>
      (await localService.invokeCapability('getAgentAvatarImage', [agentId]))?.value ?? null,
  });
}

if (holdsSingleInstanceLock) {
  if (initialLaunchArgs.deepLink) {
    primaryActivation.activate(initialLaunchArgs.deepLink.sessionId);
  }

  app.on('open-url', (event, rawUrl) => {
    event.preventDefault();
    const target = parseDeepLinkUrl(rawUrl);
    if (!target) return;
    primaryActivation.activate(target.sessionId);
  });

  app.on('second-instance', (_event, argv) => {
    // During a quit's teardown this instance still holds the lock: the new
    // launch exits, and this one relaunches the app on its way out.
    if (quitSequence.secondInstance()) {
      diagnostics?.write('second-instance-during-quit-relaunch', {});
      return;
    }
    const launched = parseLaunchArgs(argv);
    if (launched.deepLink) {
      primaryActivation.activate(launched.deepLink.sessionId);
      return;
    }
    activatePrimaryWindow();
  });

  loginShellEnvironmentReady = adoptLoginShellEnvironment(writeBootDiagnostic);
  startDaemonService();

  void app
    .whenReady()
    .then(async () => {
      const appReadyAt = Date.now();
      // Register easyhub:// deep links (with `--` argument isolation on Windows/dev) and Linux AppImage .desktop handler.
      registerDeepLinkProtocolClient(app);
      void registerLinuxAppImageDesktopEntry().then((result) => {
        if (result.status === 'failed') {
          diagnostics?.write('deep-link-linux-desktop-entry-failed', {
            path: result.path,
            error: result.error,
          });
        }
      });
      // Separate shell registrations keep dev/test Electron shortcuts from
      // replacing the installed EasyHub name and icon.
      if (process.platform === 'win32') {
        app.setAppUserModelId(desktopBrand.appId);
      }
      openDesktopDiagnostics({
        appReadyAt,
        desktopProcessStartedAt,
        desktopBootId,
        desktopBootScenario,
        softwareRenderingThisLaunch,
        crashReporterStatus: boot.crashReporterStatus,
        crashReporterErrorName: boot.crashReporterErrorName,
        gpuFallbackMarker,
        bootTimeline,
        setDiagnostics: (log) => {
          diagnostics = log;
        },
        getDiagnostics: () => diagnostics,
        reportDaemonServiceStart,
        startCrashHandlerWatch,
        eventLoopMonitor,
      });
      // The retired cookie import's leftovers go once per start; a failure never reaches the boot.
      void removeRetiredCookieImportFiles(app.getPath('userData'));
      // The desktop pet window, when its setting is on (desktop-pet-window.ts).
      desktopPet = createDesktopPetController();
      if (mainWindow) desktopPet.attachAppWindow(mainWindow);
      desktopPet.start();
      const lanes = bindSessionLanes({
        localService,
        awakeService,
        visualize,
        getTurnAttention: () => turnAttention,
        setLatestSessions: (sessions) => {
          latestSessions = sessions;
        },
        setLatestAgentPool: (agents) => {
          latestAgentPool = agents;
        },
      });
      unsubscribeAwake = lanes.unsubscribeAwake;
      unsubscribeSessionSources = lanes.unsubscribeSessionSources;
      void settingsStore
        .read()
        .then(applyDesktopSettings)
        .catch(() => {
          /* default stays enabled */
        });
      // A desktop flag changed by any other writer (a hand edit of the config
      // file included) applies here without a restart.
      const settingsWatchFailed = (error: unknown): void => {
        diagnostics?.write('desktop-settings-watch-failed', {
          message: error instanceof Error ? error.message : String(error),
        });
      };
      void settingsStore.watch(applyDesktopSettings, settingsWatchFailed).catch(settingsWatchFailed);
      diagnosticsMemoryTimer = startPowerAndMemoryWatch({
        awakeService,
        hostRole,
        corePortRelay,
        windowRoutes,
        getDiagnostics: () => diagnostics,
        getBrowserHost: () => browserHost,
        noteQuitCause,
        approveQuit: () => {
          quitApproved = true;
        },
      });
      app.on('child-process-gone', (_event, details) => {
        diagnostics?.write('child-process-gone', {
          type: details.type,
          reason: details.reason,
          exitCode: details.exitCode,
          exitText: displayExitCode(details.exitCode),
          serviceName: details.serviceName,
          name: details.name,
        });
        if (details.type === 'GPU') {
          handleGpuChildCrash(details.reason, details.exitCode);
        }
      });
      rendererBootScriptHash = process.env.ELECTRON_RENDERER_URL
        ? null
        : inlineBootScriptHash(join(import.meta.dirname, '../renderer'));
      installRendererSessionPolicy(session.defaultSession);
      // Gallery bytes leave the RPC lane here: tiles and clips become ordinary
      // cacheable, range-able resources fetched straight by the DOM. The lane
      // reads this PC's files, so only this PC's window session has it.
      registerMediaProtocol(localService, {
        isShellWebContents: (webContentsId) => windowRoutes.connectionIdFor(webContentsId) === LOCAL_CONNECTION_ID,
      });
      registerConnectionLinkIpc({
        ipcMain,
        routes: windowRoutes,
        closeWindow: (sender) => BrowserWindow.fromWebContents(sender)?.close(),
        showConnectionSettings: showLocalConnectionSettings,
      });
      await showConnectionWindow(localConnection);
      // The core reopens the windows it remembers once the host has claimed (host/window/open).
      // EASYHUB_SSH_TARGET: the core connects the target and asks this desktop for its window, beside this PC's.
      if (envSshTarget) {
        void hostRole.firstClaim
          .then(() => openEnvSshTarget(localProtocol, envSshTarget))
          .catch((error: unknown) => {
            diagnostics?.write('ssh-target-window-failed', {
              errorName: error instanceof Error ? error.name : typeof error,
            });
            console.error('Failed to open the EASYHUB_SSH_TARGET server window:', error);
          });
      }
      primaryWindowStarted = true;
      primaryActivation.flush();
      installDesktopMenu();
      // The settings read may have landed before the app was ready to host a tray.
      tray.sync();
      app.on('activate', () => {
        // A Dock click brings back a window hidden by close-to-background.
        if (mainWindow && !mainWindow.isDestroyed()) {
          activatePrimaryWindow();
          return;
        }
        // This PC's window is gone: bring it back even while server windows
        // stay open. A second click while it is being built only waits.
        void showConnectionWindow(localConnection).catch((error: unknown) => {
          console.error('Failed to recreate the EasyHub desktop window:', error);
        });
      });
    })
    .catch((error: unknown) => {
      diagnostics?.write('desktop-initialize-failed', {
        errorName: error instanceof Error ? error.name : typeof error,
        errorCode:
          typeof error === 'object' && error !== null && 'code' in error
            ? String((error as NodeJS.ErrnoException).code || '')
            : '',
      });
      console.error('Failed to initialize the EasyHub desktop window:', error);
      noteQuitCause('desktop-initialize-failed');
      quitApproved = true;
      app.quit();
    });
}

let quitRequestLogged = false;
app.on('before-quit', (event) => {
  // The first before-quit of this run names its cause; the one after the
  // disposal (quitAfterDispose) is the same quit finishing.
  if (!quitRequestLogged) {
    quitRequestLogged = true;
    const focused = BrowserWindow.getFocusedWindow();
    diagnostics?.write('quit-requested', {
      cause: quitCause ?? 'unattributed',
      windows: BrowserWindow.getAllWindows().length,
      windowFocused: focused !== null,
      uptimeMs: Math.round(process.uptime() * 1000),
    });
  }
  // Every quit entry (menu, tray, Cmd+Q, last window) quits without asking;
  // the flag lets a window hidden to the tray close for real.
  quitApproved = true;
  // The handler outlives a quitting main process; its normal exit is not a loss.
  quitFileWatcher?.stop();
  quitFileWatcher = null;
  stopCrashHandlerWatch?.();
  stopCrashHandlerWatch = null;
  for (const reporter of userInputReporters) reporter.stop();
  userInputReporters.clear();
  tray.dispose();
  if (quitAfterDispose) return;
  event.preventDefault();
  void quitSequence.begin();
});

app.on('window-all-closed', () => {
  if (process.platform === 'darwin' || !runInBackground) {
    noteQuitCause('window-all-closed');
    app.quit();
  }
});
