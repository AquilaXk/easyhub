import { existsSync, watch as watchDirectory } from 'node:fs';
import { hostname } from 'node:os';
import { join, resolve } from 'node:path';
import {
  app,
  BrowserWindow,
  clipboard,
  crashReporter,
  dialog,
  ipcMain,
  Notification,
  powerMonitor,
  powerSaveBlocker,
  screen,
  session,
  shell,
} from 'electron';
import type { InitializeResponse, WindowFocusEntry } from '../../../../packages/protocol/src/index.ts';
import { watchCore } from '../../../../packages/protocol-client/src/launch/ensure-core.mjs';
import { createLinkLog } from '../../../../packages/protocol-client/src/link-log.mjs';
import { defaultBrowserPermissionPolicy } from '../shared/browser-permission-policy';
import {
  DESKTOP_IPC,
  type DesktopAgentPoolRow,
  type DesktopRemoteAccessInfo,
  type DesktopSessionSummary,
  type DesktopSettings,
  NOTIFICATION_VOLUME_DEFAULT,
} from '../shared/contract';
import {
  ensurePrivateRuntimeRoot,
  resolveRuntimeRoot,
} from '../shared/desktop-runtime/runtime/shared/runtime-root.mjs';
import type { RemoteControllerKeyRecord, RemoteControllerKeysOwed } from '../shared/remote-controller-key';
import { setTranscriptReadDiagnosticSink } from '../shared/transcript-read-diagnostics';
import type { VisualizeHostEvent } from '../shared/visualize';
import { AgentAwakeService } from './agent-awake';
import {
  adoptLoginShellEnvironment,
  enableMainCompileCache,
  initializePostLockBootstrap,
  watchHiddenWindowQuitFile,
} from './app/bootstrap-env';
import {
  createEventLoopMonitor,
  createGpuCrashHandler,
  createRendererDiagnosticListener,
  currentProcessMemory,
  currentSystemMemory,
  reclaimRendererMemory,
} from './app/diagnostics-monitor';
import { installLocalWindowFeatures, type LocalWindowFeatureContext } from './app/local-features';
import { configureBrowserApprovalHooks, wireLocalProtocolEvents } from './app/protocol-events';
import {
  connectionPaneLayoutFile,
  connectionPartition,
  connectionRendererCaches,
  connectionStorageKey,
  connectionWindowStatePath,
  createRendererSessionPolicyInstaller,
  createWindowPresentation,
  installNavigationGuards,
  installRendererCrashRecovery,
  installRendererHangPrompt,
  installRendererLoadDiagnostics,
  pinShellZoom,
  resolveRendererTarget,
} from './app/window-policy';
import { createBackgroundWindow } from './background-window';
import { createBootTimeline } from './boot-timeline';
import { bridgeDiscoveryDirectory } from './bridge/discovery-file';
import { agentInputInFlight } from './browser/agent-input';
import { approvalSurfaceSessionId } from './browser/approval-requester';
import { browserUrlPolicyFromEnvironment } from './browser/host-policy';
import { BROWSER_PARTITION, type BrowserHost } from './browser/host-types';
import { createBrowserLoginPopup } from './browser/login-popup';
import { loginTakeoverOf } from './browser/login-takeover';
import { setPageFaultDiagnosticSink } from './browser/page-fault-diagnostics';
import { removeRetiredCookieImportFiles } from './browser/retired-import-files';
import type { ComputerHost } from './computer';
import { createBridgeServer as createComputerBridge } from './computer/bridge/bridge-server';
import { readDisplays } from './computer/host/display-reads';
import { readComputerPermissions, requestComputerPermissions } from './computer/host/permission-reads';
import { assertPublicComputerRequest } from './computer/host/request-policy';
import { bindSavedLoginOwner } from './computer/host/saved-login-owner';
import { electronWindowForNativeId } from './computer/observation/window-handles';
import type { ComputerUseOverlay } from './computer/overlay';
import type { ComputerCommand } from './computer/shared/types';
import {
  ConnectionError,
  ConnectionPool,
  createConnectionIpcRouter,
  createConnectionWindowOpener,
  createDesktopConnection,
  type DesktopConnection,
  type DesktopConnectionDependencies,
  forwardConnectionLink,
  LOCAL_CONNECTION_ID,
  registerConnectionLinkIpc,
  resolveWindowConnection,
  WindowRouteRegistry,
} from './connections';
import { createServerConnections } from './connections/server-connections';
import { createServerHostSettings } from './connections/server-host-settings';
import { localizeServerNotice } from './connections/server-notice-text';
import { createServerWindows, openEnvSshTarget } from './connections/server-window-record';
import { installDefaultContextMenu } from './context-menu';
import { coreLocalPages, createCoreLocalPages, setCoreLocalPages } from './core-local-pages';
import { observeCoreForMain } from './core-observers';
import { BootReports } from './core-port/boot-progress';
import { watchRecovery } from './core-port/failure-recovery';
import { CorePortRelay } from './core-port/relay';
import { watchCrashHandler } from './crash-handler-watch';
import { scheduleDeferredDesktopServices as scheduleAfterServiceQuiet } from './deferred-desktop-services';
import { createDesktopDiagnostics, type DesktopDiagnostics } from './desktop-diagnostics';
import { desktopIdentity } from './desktop-identity';
import { createDesktopPet, type DesktopPet, type PetWindow } from './desktop-pet-window';
import { displayExitCode } from './desktop-service-client';
import { createDesktopTray, type DesktopTray } from './desktop-tray';
import { errorDiagnosticFields } from './diagnostic-error';
import { fileSnapshots } from './file-snapshot';
import { createTranscriptTap } from './host/browser-engine/transcript';
import { claimResources } from './host/claim-resources';
import { createComputerSwitch } from './host/computer-scope';
import { HOST_CAPABILITIES } from './host/connection';
import { readHostWindowDisplayPreferences } from './host-display-preferences';
import { notifyHostListsChanged } from './host-lists-changed';
import type { IdleReclaim } from './idle-reclaim';
import { registerDesktopIpc } from './ipc';
import { acknowledgeAnnouncement, LAUNCH_VERSION_FILE, recordLaunchVersion } from './launch-version';
import { createLocalStorageRescue, type LocalStorageRescue } from './local-storage-rescue';
import { MEDIA_SCHEME, registerMediaProtocol, registerMediaScheme } from './media-protocol';
import { installNativeMenu } from './menu';
import { readDesktopModelBootstrapSnapshot } from './model-bootstrap';
import { nativeT } from './native-i18n';
import { type NotificationConversation, notificationConversationOf } from './notification-decision';
import { notificationSoundPath, playWindowsNotificationSound, scaledNotificationSound } from './notification-sound';
import {
  activateDesktopWindow,
  createPrimaryWindowActivation,
  openDesktopNotificationSession,
} from './notification-window';
import { flushPaneLayoutFiles } from './pane-layout-file';
import { createPcAccess, type PcAccess, pendingRevokesFile } from './pc-access';
import { createPcNotificationView } from './pc-notification-view';
import { tagRendererSurface } from './process-memory-diagnostics';
import { createProtocolConnection } from './protocol/connection';
import { reportDefaultsSeparation } from './protocol/defaults-separation';
import { createLocalHostRole, readOrCreateHostId } from './protocol/desktop-host-wiring';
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
import { createDesktopQuitSequence, stopCoreForQuit } from './quit-sequence';
import type { RemoteHostWindows } from './remote-host-windows';
import { watchHostListsFeed } from './remote-hosts';
import { showRemoteScreenIndicator } from './remote-screen/screen-indicator';
import { installRendererConsoleErrorTail } from './renderer-console-error-tail';
import { inlineBootScriptHash, withInlineBootScript } from './renderer-csp';
import { screenSessionIds } from './screen-sessions';
import { type SecureDesktopInstaller, secureDesktopInstallerFor } from './secure-desktop';
import { createAccountAdminCheck } from './secure-desktop/account-admin';
import { hostDeviceName } from './session-device';
import { DesktopSettingsStore, desktopSettingsPort } from './settings-store';
import { captureTakeoverOrDecline } from './takeover-capture';
import { TAKEOVER_EXPIRED_REASON, takeoverGate } from './takeover-gate';
import { createTakeoverStateHandler } from './takeover-state';
import type { TurnAttention } from './turn-attention';
import { desktopUpdater, startAutoUpdater } from './updater';
import { coreLaunches } from './updater-core';
import { computerUseOperates, createUserInputReporter, type UserInputReporter } from './user-input-report';
import { installViewportGuard } from './viewport-guard';
import { VisualizeBridgeServer } from './visualize/bridge-server';
import { createDesktopVisualize } from './visualize/host';
import { installWhatsNewAcknowledge } from './whats-new-acknowledge';
import {
  configureTitleBarThemePersistence,
  DESKTOP_WINDOW_OPTIONS,
  initialTitleBarWindowOverrides,
  installDesktopWindowMaterial,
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
// With no window to close, a start check ends the app by creating this file in its profile.
if (desktopWindowHeldHidden) watchHiddenWindowQuitFile(desktopUserData, noteQuitCause);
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
    void startDeferredDesktopServices();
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
const playNotificationSound = async (): Promise<string> => {
  if (notificationVolume === 0) return 'suppressed:volume-muted';
  return playWindowsNotificationSound(
    scaledNotificationSound(
      notificationSoundPath({
        packaged: app.isPackaged,
        resourcesPath: process.resourcesPath,
        appPath: app.getAppPath(),
      }),
      notificationVolume,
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
});
let unsubscribeSessionSources: (() => void) | null = null;
const applyDesktopSettings = (settings: DesktopSettings): void => {
  awakeService.setEnabled(settings.keepAwake !== false);
  notificationVolume = settings.notificationVolume;
  runInBackground = settings.runInBackground !== false;
  syncDesktopTray();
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
const hostRole = createLocalHostRole({
  showScreenIndicator: showRemoteScreenIndicator,
  // Where this desktop keeps what the core launches for ssh (server cores, the askpass helper): sent with host/claim.
  resources: claimResources(app.isPackaged, process.resourcesPath, existsSync),
  protocol: localProtocol,
  hostId: readOrCreateHostId(desktopUserData),
  browser: () => {
    if (!browserHost) throw new Error('The in-app browser is not open.');
    return browserHost.hostRole();
  },
  // The engine lane's record of every host/browser/* call, for the golden replay: a development build only, into the folder
  // EASYHUB_BROWSER_TRANSCRIPT names (a diagnostics location, not a choice of implementation).
  browserEngineTranscript: createTranscriptTap({
    dir: process.env.EASYHUB_BROWSER_TRANSCRIPT,
    devBuild: !app.isPackaged,
  }),
  visualize: () => ({
    execute: (command) => visualize.execute(command),
    exportForDevice: (command) => visualize.exportForDevice(command),
    snapshot: () => visualize.hostSnapshot(),
  }),
  onVisualizePublishFailed: (error) => reportVisualizePublishFailure('host', error),
  onBrowserViewFailed: (error) =>
    diagnostics?.write('browser-view-frames-failed', {
      ...errorDiagnosticFields(error),
    }),
  onUpdaterInstallFailed: (error) =>
    diagnostics?.write('updater-install-failed', {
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
    pixels: { blobChunkBytes: () => coreInitialized.get(LOCAL_CONNECTION_ID)?.limits?.maxBlobPutChunkBytes },
    environment: {
      ready: app.whenReady(),
      sources: () => ({ power: powerMonitor, screen }),
      onError: (error) => console.warn('[easyhub-computer] environment takeover report failed:', error),
    },
    desktopHostScreen: () => {
      const host = computerControlEnabled ? computerHost : null;
      if (!host) return null;
      return {
        assertPublic: assertPublicComputerRequest,
        answer: (command, signal) => host.answerBridgeCommand(command as ComputerCommand, signal),
        displays: readDisplays,
      };
    },
    desktopHostCommand: () => {
      const host = computerControlEnabled ? computerHost : null;
      if (!host) return null;
      return {
        assertPublic: assertPublicComputerRequest,
        answerBridgeCommand: (command, signal) => host.answerBridgeCommand(command as ComputerCommand, signal),
      };
    },
    desktopHostProcessFate: () => (computerControlEnabled ? computerHost : null),
    computerSwitch,
  },
  notifications: {
    // A server's fixed words arrive in English (its core has no UI language): shown in this PC's.
    createNotification: (content) =>
      new Notification({
        ...localizeServerNotice(content, nativeT),
        ...(process.platform === 'win32' ? {} : { icon: trayIconPath() ?? undefined }),
        silent: process.platform === 'win32',
      }),
    ...(process.platform === 'win32' ? { playSound: () => playNotificationSound() } : {}),
    // A click opens the session the toast names; a session the pet overlay shows has no toast.
    activate: (threadId) => primaryActivation.activate(threadId),
    showsThread: (threadId) => desktopPet?.showsSession(threadId) ?? false,
    diagnostic: (event, details) => diagnostics?.write(event, details),
    translate: (key) => nativeT(key),
    isSupported: () => Notification.isSupported(),
    idleSeconds: () => powerMonitor.getSystemIdleTime(),
    // A click on a server's notification brings that server's window forward (on the thread it names).
    focusConnection: (connectionId, threadId) => focusConnectionWindow(connectionId, threadId),
  },
  windows: {
    // The core asks for a saved server's window (it has connected the server already): a record is made from the params and its window opens.
    open: async (params) => {
      const existing = connectionWindows.get(params.connectionId);
      const opened = await serverWindows.open(params);
      const current = connectionWindows.get(params.connectionId);
      if (!opened || !current || current.isDestroyed()) return { opened: false };
      if (params.windowToken) serverWindowTokens.set(current, params.windowToken);
      else serverWindowTokens.delete(current);
      return { opened: true, created: current !== existing };
    },
    close: (connectionId) => {
      const window = connectionWindows.get(connectionId);
      if (window && !window.isDestroyed()) {
        closingByCore.add(window);
        // Acknowledge only after this window can no longer be focused by the next open.
        window.destroy();
      }
    },
    focus: (connectionId, sessionId) => focusConnectionWindow(connectionId, sessionId),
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
    diagnostics?.write('host-claim-failed', {
      message: error instanceof Error ? error.message : String(error),
      ...(typeof kind === 'string' ? { kind } : {}),
    });
  },
  onHostFault: (where, error) =>
    diagnostics?.write('host-handler-failed', {
      where,
      ...errorDiagnosticFields(error),
    }),
});
hostRoleReady = true;

/** Shows a connection's window (`local` is the main window), on `sessionId` when one is named. */
function focusConnectionWindow(connectionId: string, sessionId: string | undefined): void {
  const window = connectionWindows.get(connectionId);
  if (!window || window.isDestroyed()) {
    const connection = connectionId === LOCAL_CONNECTION_ID ? localConnection : connectionPool.get(connectionId);
    if (!connection) return;
    void showConnectionWindow(connection)
      .then(() => {
        const shown = connectionWindows.get(connectionId);
        if (sessionId && shown && !shown.isDestroyed()) openDesktopNotificationSession(shown, sessionId);
      })
      .catch(() => {});
    return;
  }
  if (!sessionId || !openDesktopNotificationSession(window, sessionId)) activateDesktopWindow(window);
}

/** Every window's state for the core's server notifier (`host/state/set` windowFocus, a method every core serves). */
function publishWindowFocus(): void {
  const windowHost = hostRole.host.windowHost;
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
}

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
let desktopTray: DesktopTray | null = null;
const backgroundWindow = createBackgroundWindow({
  enabled: () => runInBackground,
  quitting: () => quitApproved || quitAfterDispose,
});

function trayIconPath(): string | null {
  const name = process.platform === 'win32' ? 'easyhub.ico' : 'easyhub.png';
  return (
    [...(app.isPackaged ? [join(process.resourcesPath, name)] : []), join(app.getAppPath(), 'build', name)].find(
      (candidate) => existsSync(candidate)
    ) ?? null
  );
}

/** Windows and Linux carry a tray icon from launch, whatever the close
 *  setting; macOS has its Dock icon. */
function syncDesktopTray(): void {
  if (quitApproved || process.platform === 'darwin' || !app.isReady()) {
    desktopTray?.dispose();
    desktopTray = null;
    return;
  }
  if (desktopTray) return;
  const iconPath = trayIconPath();
  if (!iconPath) return;
  desktopTray = createDesktopTray({
    iconPath,
    open: activatePrimaryWindow,
    reload: () => {
      const reload = mainWindow && interfaceReloads.get(mainWindow);
      if (!reload) return;
      diagnostics?.write('renderer-reload-from-tray');
      reload();
      activatePrimaryWindow();
    },
    quit: () => {
      noteQuitCause('tray');
      app.quit();
    },
  });
}

let disposalPromise: Promise<void> | null = null;
const DESKTOP_DISPOSE_TIMEOUT_MS = 4_000;
/** The whole quit teardown's bound: the dispose (4 s), the core's stop request and exit wait (5 s), and margin. */
const DESKTOP_QUIT_TEARDOWN_TIMEOUT_MS = 15_000;
// Bounds persist per connection: each open window's writer, and the final
// flushes of the ones already closed.
const windowStates = new Map<BrowserWindow, ReturnType<typeof persistWindowState>>();
let windowStateFlush: Promise<void> = Promise.resolve();
let diagnosticsMemoryTimer: NodeJS.Timeout | null = null;
let idleReclaim: IdleReclaim | null = null;
const eventLoopMonitor = createEventLoopMonitor(() => diagnostics);
let deferredServicesPromise: Promise<void> | null = null;
let deferredServicesScheduled = false;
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

function installDesktopMenu(): void {
  installNativeMenu(Boolean(process.env.ELECTRON_RENDERER_URL), {
    // The OS window stays in Electron; the daemon owns both remote transports.
    showRemoteAccess: () => {
      void (async () => {
        const info = await remoteAccessInfo();
        if (!info) return;
        const { showRemoteAccessWindow } = await import('./remote-access-window');
        await showRemoteAccessWindow(info, mainWindow);
      })().catch((error: unknown) => {
        console.error('Failed to open the remote access window:', error);
      });
    },
  });
}

function startDeferredDesktopServices(): Promise<void> {
  if (deferredServicesPromise) return deferredServicesPromise;
  const startedAt = Date.now();
  diagnostics?.write('deferred-services-start', {});
  // The relay starts at core boot from config (remote.enabled); the core is serving once the connection is open.
  deferredServicesPromise = localConnection.protocol
    .whenSynced()
    .then(() => {
      diagnostics?.write('deferred-services-ready', { durationMs: Date.now() - startedAt });
    })
    .catch((error: unknown) => {
      diagnostics?.write('deferred-services-failed', {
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

async function remoteAccessInfo(options?: { activate?: boolean }): Promise<DesktopRemoteAccessInfo | null> {
  const descriptor = await localService.invokeDesktopOperation('remoteAccessInfo', [options?.activate !== false]);
  const { remoteAccessInfoFromDescriptor } = await import('./remote-access-window');
  return remoteAccessInfoFromDescriptor(descriptor);
}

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
let remoteHostWindows: Promise<RemoteHostWindows> | null = null;
function remoteHostsHandle(): RemoteHostWindows {
  remoteHostWindows ??= (async () => {
    const { createRemoteHostWindows } = await import('./remote-host-windows');
    return createRemoteHostWindows(localProtocol, join(import.meta.dirname, '../preload/remote-window.js'), {
      showConnectionSettings: showLocalConnectionSettings,
    });
  })();
  const ready = remoteHostWindows;
  return {
    list: async () => (await ready).list(),
    connectByCode: async (code) => (await ready).connectByCode(code),
    open: async (id) => (await ready).open(id),
    forget: async (id) => (await ready).forget(id),
    rename: async (id, name) => (await ready).rename(id, name),
  };
}

function scheduleDeferredDesktopServices(window: BrowserWindow): void {
  if (deferredServicesScheduled || deferredServicesPromise) return;
  deferredServicesScheduled = true;
  scheduleAfterServiceQuiet(window, {
    awaitServiceReady: () => localConnection.start().catch(() => firstLocalAttachment.promise),
    start: () => {
      void startDeferredDesktopServices().catch((error: unknown) => {
        console.error('Failed to start deferred Desktop services:', error);
      });
      diagnostics?.write('updater-start', {});
      startAutoUpdater(
        async () => {
          await disposeDesktopResources();
          // The quit sequence does not run after this (quitAfterDispose), so a core this app started ends here.
          await stopLocalCore();
          quitAfterDispose = true;
        },
        async () => {
          const update = (await localProtocol.call('config/getUpdateSettings', {})) as { autoUpdate?: boolean } | null;
          return typeof update?.autoUpdate === 'boolean' ? update.autoUpdate : undefined;
        },
        (message, data) => {
          diagnostics?.write('updater', { message, ...data });
        }
      );
    },
    onReady: () => diagnostics?.write('deferred-services-quiet-phase', {}),
    onCancelled: () => {
      deferredServicesScheduled = false;
    },
    onError: (error) => {
      diagnostics?.write('deferred-services-schedule-failed', {
        errorName: error instanceof Error ? error.name : typeof error,
      });
    },
  });
}

function disposeDesktopResources(): Promise<void> {
  // Toasts this app still shows go with it.
  hostRole.host.closeNotifications();
  if (diagnosticsMemoryTimer) {
    clearInterval(diagnosticsMemoryTimer);
    diagnosticsMemoryTimer = null;
  }
  eventLoopMonitor.stop();
  idleReclaim?.dispose();
  idleReclaim = null;
  unsubscribeAwake?.();
  unsubscribeAwake = null;
  unsubscribeSessionSources?.();
  unsubscribeSessionSources = null;
  unsubscribeServiceSettings?.();
  unsubscribeServiceSettings = null;
  unsubscribeTakeovers?.();
  unsubscribeTakeovers = null;
  browserLogin.dispose();
  takeoverGate.dispose();
  unsubscribeUpdaterRelay?.();
  unsubscribeUpdaterRelay = null;
  unsubscribeCoreObservers?.();
  unsubscribeCoreObservers = null;
  awakeService.dispose();
  computerUseOverlay?.dispose();
  computerUseOverlay = null;
  desktopPet?.dispose();
  desktopPet = null;
  if (!disposalPromise) {
    diagnostics?.write('desktop-stop');
    // Paired phones' whole-PC screen sessions release their held keys and
    // buttons first, within SCREEN_QUIT_BUDGET_MS (Windows' hung-app timeout)
    // however long the rest of the teardown takes.
    const screensStopped = browserHost?.stopRemoteScreens() ?? Promise.resolve();
    const browserAndComputerCleanup = (async () => {
      await browserHost?.dispose();
      await browserHostDisposal;
      await computerHost?.dispose();
      await visualizeBridge.stop();
      visualize.dispose();
    })();
    const cleanup = Promise.all([
      browserAndComputerCleanup,
      // Quit detaches from every server: this process's connections to their cores close (the core closes the tunnels; the servers'
      // daemons keep running).
      serverConnections.closeAll(),
      Promise.resolve(stopHostListsFeed()),
      Promise.resolve(corePortRelay.dispose()),
      localConnection.dispose(),
      windowStateFlush,
      ...[...windowStates.values()].map((state) => state.flush()),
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
}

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

// Windows vanish the moment a quit begins; detach, daemon stop and the
// PostgreSQL behind it finish in this still-running main process afterwards.
const quitSequence = createDesktopQuitSequence({
  windows: () => BrowserWindow.getAllWindows(),
  teardown: async () => {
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
const serverWindowTokens = new WeakMap<BrowserWindow, string>();
const closingByCore = new WeakSet<BrowserWindow>();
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

function reportWindowFocusChanges(window: BrowserWindow): void {
  window.on('show', publishWindowFocus);
  window.on('hide', publishWindowFocus);
  window.on('focus', publishWindowFocus);
  window.on('blur', publishWindowFocus);
  window.on('minimize', publishWindowFocus);
  window.on('restore', publishWindowFocus);
  publishWindowFocus();
}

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
  // Routed before anything can load: every IPC call from this window is
  // answered by this connection, and nothing else.
  windowRoutes.register(window.webContents, connection.id);
  connectionWindows.set(connection.id, window);
  // The core's server notifier asks whether a window is on screen (windowFocus).
  reportWindowFocusChanges(window);
  installDesktopWindowMaterial(window, writeBootDiagnostic);
  // The user's operations in this window reach its connection's runtime.
  const inputReporter = createUserInputReporter({
    report: (at) => connection.protocol?.noteUserInput(at),
  });
  // Not while Computer Use is executing a command against this window (its
  // Browser Use pages, which live inside it, follow the same rule).
  const computerUseOnWindow = () => computerUseOperates(hostRole.computerPill, electronWindowForNativeId, window);
  inputReporter.watch(window.webContents, computerUseOnWindow);
  userInputReporters.add(inputReporter);
  window.once('closed', () => {
    inputReporter.stop();
    userInputReporters.delete(inputReporter);
  });
  if (savedState?.maximized) window.maximize();
  const windowState = persistWindowState(window, statePath);
  windowStates.set(window, windowState);
  // A person's input on a Browser Use page counts; the agent's (and a paired
  // phone's) CDP input raises the same events and is excluded while in flight,
  // as the pane's own takeover rule does (browser/native-view.ts watch).
  const windowBrowserHost = local
    ? installLocalWindowFeatures(localWindowFeatureContext, window, (guest) => {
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
    noteQuitCause('os-session-end');
    quitApproved = true;
  });
  pinShellZoom(window);
  const reloadRenderer = () => {
    if (quitApproved || quitAfterDispose || window.isDestroyed() || window.webContents.isDestroyed()) return;
    window.webContents.reload();
  };
  const localStorageRescue = createLocalStorageRescue({
    endRenderer: () => {
      if (!window.isDestroyed() && !window.webContents.isDestroyed()) window.webContents.forcefullyCrashRenderer();
    },
    report: (details) => diagnostics?.write('local-storage-backend-lost', details),
  });
  const disposeWindowIpc = installWindowIpc(window, connection, windowBrowserHost, localStorageRescue);
  // A server window hears that the saved hosts changed; its link and notices, its OS notifications and its reopening at the
  // next launch are the core's.
  const stopLinkForward = local ? () => {} : forwardConnectionLink(window.webContents);
  windowIpcDisposers.set(window, () => {
    disposeWindowIpc();
    stopLinkForward();
  });
  diagnostics?.write('window-created', {
    totalMs: Date.now() - startupStartedAt,
  });

  const onRendererDiagnostic = createRendererDiagnosticListener(
    window,
    connection,
    writeBootDiagnostic,
    () => diagnostics
  );
  ipcMain.on(DESKTOP_IPC.rendererDiagnostic, onRendererDiagnostic);
  // The renderer's notice was on screen: retire the pending update announcement.
  if (local) {
    installWhatsNewAcknowledge(ipcMain, window, {
      version: app.getVersion(),
      launchRecorded: () => Promise.resolve(launchFollowsUpdate),
      acknowledge: (version) => acknowledgeAnnouncement(launchVersionPath(), version, launchRecordWriteFailure),
    });
  }
  diagnostics?.write('ipc-ready', {
    totalMs: Date.now() - startupStartedAt,
  });

  installRendererConsoleErrorTail(window.webContents, startupStartedAt, (fields) =>
    diagnostics?.write('renderer-console-error', fields)
  );
  installDefaultContextMenu(window.webContents);

  installRendererLoadDiagnostics({
    window,
    local,
    startupStartedAt,
    presentation: () => presentation,
    getDiagnostics: () => diagnostics,
    getProcessMemory: () => currentProcessMemory(windowRoutes),
    installDesktopMenu,
    relabelTray: () => desktopTray?.relabel(),
    notifyLanguageChanged: () => {
      void localService.invokeDesktopOperation('notifySettingsChanged', ['desktop']).catch(() => {});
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
    isQuitting: () => quitAfterDispose,
    getDiagnostics: () => diagnostics,
    getProcessMemory: () => currentProcessMemory(windowRoutes),
    getSystemMemory: currentSystemMemory,
    getCrashReporterStatus: () => boot.crashReporterStatus,
  });
  // A reload the user asked for. A hung renderer loads nothing, so a live one is ended and the recovery above loads the
  // interface in a new one; one that already ended is loaded again as it is.
  const reloadInterface = () => {
    if (quitApproved || quitAfterDispose || window.isDestroyed() || window.webContents.isDestroyed()) return;
    if (window.webContents.isCrashed()) {
      reloadRenderer();
      return;
    }
    reloadRequested = true;
    window.webContents.forcefullyCrashRenderer();
  };
  interfaceReloads.set(window, reloadInterface);
  installRendererHangPrompt({
    window,
    reloadInterface,
    isQuitting: () => quitApproved || quitAfterDispose,
    getDiagnostics: () => diagnostics,
  });

  installNavigationGuards(window, isAllowedNavigation);
  const presentation = createWindowPresentation({
    window,
    startupStartedAt,
    desktopWindowHeldHidden,
    getDiagnostics: () => diagnostics,
    afterRendererReady: local
      ? () => {
          // Idempotent fallback for recreated windows; the primary boot starts
          // this concurrently before renderer navigation.
          startDaemonService();
          scheduleDeferredDesktopServices(window);
        }
      : () => {},
  });
  installWindowCloseCleanup(window, connection, windowState, presentation, onRendererDiagnostic);

  try {
    diagnostics?.write('renderer-navigation-start', {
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

/** This window's handler table: one ipcMain registration per channel serves
 *  every window, and the router hands each call to its sender's table.
 *  Returns the disposer for both. */
function installWindowIpc(
  window: BrowserWindow,
  connection: DesktopConnection,
  windowBrowserHost: BrowserHost | null,
  localStorageRescue: LocalStorageRescue
): () => void {
  const local = connection.kind === 'local';
  const ipcScope = ipcRouter.scope(window.webContents.id, connection.id);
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
      invokeCapability: (capability, args, sessionId) => localService.invokeCapability(capability, args, sessionId),
      readCapabilities: (requests) => localService.readCapabilities(requests),
      // A server on its own logins reads its own quota.
      inUse: () => !serverHostSettings.modelAccess(connection.id).serverLogin,
      isProviderAllowed: (provider) => {
        const allowed = serverHostSettings.modelAccess(connection.id).allowedProviders;
        return allowed === null || allowed.includes(provider);
      },
    },
    protocol: connection.protocol,
    pcCore: localProtocol,
    ...(local ? { prepareConfirmedAllowAllActions: () => localCoreConfirmation } : {}),
    corePort: corePortRelay,
    // The updater and the notification sound are this PC's: a server window
    // gets neither (its channels are refused by the feature gates).
    ...(local && process.platform === 'win32' ? { previewNotificationSound: playNotificationSound } : {}),
    ...(local ? { updater: desktopUpdater } : {}),
    // This PC's settings, Browser Use, Computer Use and phone access exist only
    // in this PC's window; a server window refuses them (feature gates).
    ...(windowBrowserHost
      ? {
          browserHost: windowBrowserHost,
          browserLogin,
          computer: {
            readPermissions: readComputerPermissions,
            requestPermissions: requestComputerPermissions,
          },
          visualize,
        }
      : {}),
    remoteHosts: remoteHostsHandle(),
    paneLayoutFile: connectionPaneLayoutFile(connection, profileFileFailure('pane-layout-file-failed')),
    rendererCaches: connectionRendererCaches(connection, profileFileFailure),
    localStorageRescue,
  });
  return () => {
    removeWindowIpc();
    ipcScope.dispose();
  };
}

function installWindowCloseCleanup(
  window: BrowserWindow,
  connection: DesktopConnection,
  windowState: ReturnType<typeof persistWindowState>,
  presentation: ReturnType<typeof createWindowPresentation>,
  onRendererDiagnostic: ReturnType<typeof createRendererDiagnosticListener>
): void {
  window.on('closed', () => {
    presentation.cancelShowDeadline();
    diagnostics?.write('window-closed');
    presentation.detach();
    ipcMain.removeListener(DESKTOP_IPC.rendererDiagnostic, onRendererDiagnostic);
    windowStates.delete(window);
    windowStateFlush = Promise.all([windowStateFlush, windowState.flush().finally(() => windowState.dispose())]).then(
      () => undefined,
      (error: unknown) => {
        console.error('Failed to flush desktop window state:', error);
      }
    );
    windowIpcDisposers.get(window)?.();
    windowIpcDisposers.delete(window);
    const current = connectionWindows.get(connection.id) === window;
    if (current) connectionWindows.delete(connection.id);
    publishWindowFocus();
    if (connection.kind !== 'local') {
      if (current) {
        serverWindows.release(connection.id);
        void serverConnections.detach(connection.id).catch((error: unknown) => {
          console.error(`Failed to detach from ${connection.name}:`, error);
        });
      }
      hostRole.host.windowHost?.windowClosed(
        connection.id,
        !quitApproved && !closingByCore.has(window),
        serverWindowTokens.get(window)
      );
    }
  });
}

/** Opens the desktop's diagnostics log and writes the boot timeline into it. */
function startDesktopDiagnostics(appReadyAt: number): void {
  const log = createDesktopDiagnostics(join(app.getPath('userData'), 'logs', 'desktop-diagnostics.jsonl'), {
    appVersion: app.getVersion(),
    packaged: app.isPackaged,
    bootId: desktopBootId,
    ...(desktopBootScenario ? { scenario: desktopBootScenario } : {}),
  });
  diagnostics = log;
  setTranscriptReadDiagnosticSink((entry) => {
    diagnostics?.write('transcript-read', { ...entry });
  });
  setPageFaultDiagnosticSink((entry) => diagnostics?.write('browser-page-fault', { ...entry }));
  log.write('process-entry', {
    occurredAt: new Date(desktopProcessStartedAt).toISOString(),
    totalMs: 0,
  });
  log.write('app-ready', {
    totalMs: appReadyAt - desktopProcessStartedAt,
  });
  // The daemon handshake is already running (started before whenReady);
  // stamp its start into the timeline now that the sink exists.
  reportDaemonServiceStart();
  bootTimeline.open(log, () =>
    log.write('desktop-start', {
      totalMs: Date.now() - desktopProcessStartedAt,
      electronVersion: process.versions.electron,
      chromeVersion: process.versions.chrome,
      nodeVersion: process.versions.node,
      sessionProcess: 'daemon',
      gpuRendering: softwareRenderingThisLaunch ? 'software-fallback' : 'hardware',
      crashReporterStatus: boot.crashReporterStatus,
      ...(boot.crashReporterErrorName ? { crashReporterErrorName: boot.crashReporterErrorName } : {}),
      ...(gpuFallbackMarker ? { gpuFallbackCrashes: gpuFallbackMarker.crashesInWindow } : {}),
    })
  );
  startCrashHandlerWatch();
  eventLoopMonitor.start();
}

/** Keep-awake, taskbar attention and the turn notifier feed on
 *  the session state, roster and agent pool lanes. */
function subscribeSessionLanes(): void {
  // Keep-awake + taskbar attention feed on the same session state lane.
  unsubscribeAwake = localService.subscribe((snapshot) => {
    awakeService.onSnapshot(snapshot);
    turnAttention?.onSnapshot(snapshot);
  });
  // Every session's roster and the agent pool, not just the active pane:
  // the final-answer rule needs background work as well as turn state.
  const unsubscribeRoster = localService.subscribeSessions((sessions) => {
    latestSessions = sessions;
    // Visualize holds the panel while a session's agent turn runs.
    void visualize.observeTurns(sessions);
  });
  const unsubscribeAgents = localService.subscribeAgentPool((agents) => {
    latestAgentPool = agents;
  });
  unsubscribeSessionSources = () => {
    unsubscribeRoster();
    unsubscribeAgents();
  };
}

/** Sleep, shutdown and network changes keep the relay and server links honest;
 *  a timer samples process memory into the diagnostics log. */
function watchPowerAndNetwork(): void {
  // macOS/Linux shutdown or logoff: the OS ends the session, nobody is asked.
  powerMonitor.on('shutdown', () => {
    noteQuitCause('os-shutdown');
    quitApproved = true;
  });
  powerMonitor.on('resume', () => {
    // The blocker may have been dropped across sleep; re-assert it, and
    // redial the relay leg instead of waiting for the ping cycle.
    awakeService.reevaluate();
    hostRole.host.reports.power('resume');
    // A window's core socket may have died silently across sleep: each window's port closes and the window reopens it,
    // reading its state afresh (what the old state bridge's resume resend did).
    corePortRelay.closeAll('system resume');
  });
  // The core pauses the server links (host/power): no attempts, no failure shown; on resume each probes before it touches its tunnel.
  powerMonitor.on('suspend', () => {
    hostRole.host.reports.power('suspend');
  });
  diagnosticsMemoryTimer = setInterval(
    () => {
      diagnostics?.write('process-memory', {
        ...currentProcessMemory(windowRoutes),
        browserPages: browserHost?.pageRetention() ?? [],
        systemMemory: currentSystemMemory(),
      });
    },
    // EASYHUB_MEMORY_SAMPLE_MS shortens the period for a development run that attributes memory.
    Math.max(2_000, Number(process.env.EASYHUB_MEMORY_SAMPLE_MS) || 5 * 60 * 1000)
  );
  diagnosticsMemoryTimer.unref();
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
  app.on('second-instance', () => {
    // During a quit's teardown this instance still holds the lock: the new
    // launch exits, and this one relaunches the app on its way out.
    if (quitSequence.secondInstance()) {
      diagnostics?.write('second-instance-during-quit-relaunch', {});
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
      // Separate shell registrations keep dev/test Electron shortcuts from
      // replacing the installed EasyHub name and icon.
      if (process.platform === 'win32') {
        app.setAppUserModelId(desktopBrand.appId);
      }
      startDesktopDiagnostics(appReadyAt);
      // The retired cookie import's leftovers go once per start; a failure never reaches the boot.
      void removeRetiredCookieImportFiles(app.getPath('userData'));
      // The desktop pet window, when its setting is on (desktop-pet-window.ts).
      desktopPet = createDesktopPetController();
      if (mainWindow) desktopPet.attachAppWindow(mainWindow);
      desktopPet.start();
      subscribeSessionLanes();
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
      watchPowerAndNetwork();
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
      syncDesktopTray();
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
  stopCrashHandlerWatch?.();
  stopCrashHandlerWatch = null;
  for (const reporter of userInputReporters) reporter.stop();
  userInputReporters.clear();
  desktopTray?.dispose();
  desktopTray = null;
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
