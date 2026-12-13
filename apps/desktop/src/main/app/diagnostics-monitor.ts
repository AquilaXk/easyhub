import { freemem, totalmem } from 'node:os';
import { app, BrowserWindow, dialog, webContents } from 'electron';
import { createLinkLog } from '../../../../../packages/protocol-client/src/link-log.mjs';
import { normalizeTranscriptReadDiagnostic } from '../../shared/transcript-read-diagnostics';
import { browserPageWindow } from '../browser/page-window';
import { type ConnectionIdentity, LOCAL_CONNECTION_ID, type WindowRouteRegistry } from '../connections';
import { windowIdFor } from '../core-port/window-ids';
import type { DesktopDiagnostics } from '../desktop-diagnostics';
import { fileSnapshots } from '../file-snapshot';
import { type GpuFallbackEnvironment, gpuFallbackDecision, writeGpuFallbackMarker } from '../gpu-recovery';
import { purgeRendererMemory } from '../idle-reclaim';
import { nativeT } from '../native-i18n';
import { sampleProcessMemory, shellRendererWorkingSet } from '../process-memory-diagnostics';
import {
  normalizeRendererComposerActionDiagnostic,
  normalizeRendererCoreLinkDiagnostic,
  normalizeRendererDiagnostic,
  normalizeRendererFollowRearmDiagnostic,
  normalizeRendererFollowReleaseDiagnostic,
  normalizeRendererLongTaskDiagnostic,
  normalizeRendererWhatsNewDiagnostic,
} from '../renderer-recovery';
import { connectionStorageKey } from './window-policy';

// Dropped caches shrink the renderer only once V8 collects them: read at once,
// afterKb always equalled beforeKb (8 of 8 records), so the record waits.
const RENDERER_RECLAIM_SETTLE_MS = 60_000;
const DIAGNOSTICS_EVENT_LOOP_INTERVAL_MS = 1_000;
const DIAGNOSTICS_EVENT_LOOP_LAG_MS = 250;

export function currentProcessMemory(windowRoutes: WindowRouteRegistry) {
  return sampleProcessMemory({
    getAppMetrics: () => app.getAppMetrics(),
    getAllWebContents: () => webContents.getAllWebContents(),
    browserPageWindow,
    ownerWindow: (contents) => BrowserWindow.fromWebContents(contents),
    connectionIdFor: (id) => windowRoutes.connectionIdFor(id),
    localConnectionId: LOCAL_CONNECTION_ID,
  });
}

/** Working set of the app's own shell renderers, for the idle-reclaim record. */
export function rendererWorkingSetKb(windowRoutes: WindowRouteRegistry): {
  workingSetKb: number;
  processes: number;
} {
  try {
    return shellRendererWorkingSet(currentProcessMemory(windowRoutes));
  } catch {
    return { workingSetKb: 0, processes: 0 };
  }
}

export function currentSystemMemory() {
  const freeBytes = freemem();
  const totalBytes = totalmem();
  return {
    freeKb: Math.round(freeBytes / 1024),
    totalKb: Math.round(totalBytes / 1024),
    pressurePercent: totalBytes > 0 ? Math.round((1 - freeBytes / totalBytes) * 1_000) / 10 : 0,
  };
}

export function createEventLoopMonitor(getDiagnostics: () => DesktopDiagnostics | null) {
  let timer: NodeJS.Timeout | null = null;
  return {
    start(): void {
      if (timer) return;
      let expectedAt = Date.now() + DIAGNOSTICS_EVENT_LOOP_INTERVAL_MS;
      timer = setInterval(() => {
        const now = Date.now();
        const durationMs = now - expectedAt;
        expectedAt = now + DIAGNOSTICS_EVENT_LOOP_INTERVAL_MS;
        if (durationMs < DIAGNOSTICS_EVENT_LOOP_LAG_MS) return;
        getDiagnostics()?.write('main-event-loop-lag', {
          durationMs: Math.min(60_000, Math.round(durationMs)),
        });
      }, DIAGNOSTICS_EVENT_LOOP_INTERVAL_MS);
      timer.unref();
    },
    stop(): void {
      if (!timer) return;
      clearInterval(timer);
      timer = null;
    },
  };
}

/** Hands a heavy renderer's memory back and reports the working set once it settles. */
export async function reclaimRendererMemory(
  window: BrowserWindow,
  windowRoutes: WindowRouteRegistry,
  getDiagnostics: () => DesktopDiagnostics | null
): Promise<void> {
  if (window.isDestroyed()) return;
  fileSnapshots.clear();
  const startedAt = Date.now();
  const before = rendererWorkingSetKb(windowRoutes);
  await purgeRendererMemory(window.webContents);
  const totalMs = Date.now() - startedAt;
  setTimeout(() => {
    getDiagnostics()?.write('renderer-idle-reclaim', {
      beforeKb: before.workingSetKb,
      afterKb: rendererWorkingSetKb(windowRoutes).workingSetKb,
      shellProcesses: before.processes,
      totalMs,
      settleMs: RENDERER_RECLAIM_SETTLE_MS,
    });
  }, RENDERER_RECLAIM_SETTLE_MS).unref();
}

export function createGpuCrashHandler(options: {
  softwareRenderingThisLaunch: boolean;
  gpuFallbackEnvironment: GpuFallbackEnvironment;
  isQuitting: () => boolean;
  getMainWindow: () => BrowserWindow | null;
  getDiagnostics: () => DesktopDiagnostics | null;
  noteQuitCause: (cause: string) => void;
  approveQuit: () => void;
}) {
  let gpuCrashTimes: number[] = [];
  let gpuFallbackScheduled = options.softwareRenderingThisLaunch;
  let gpuFallbackPromptOpen = false;

  return function handleGpuChildCrash(reason: string, exitCode: number): void {
    if (gpuFallbackScheduled || options.isQuitting()) return;
    const decision = gpuFallbackDecision(gpuCrashTimes, {
      platform: process.platform,
      type: 'GPU',
      reason,
    });
    gpuCrashTimes = decision.crashes;
    if (decision.action !== 'engage' || process.platform !== 'win32') return;
    try {
      writeGpuFallbackMarker(
        app.getPath('userData'),
        {
          engagedAt: Date.now(),
          crashesInWindow: decision.crashes.length,
        },
        {
          ...options.gpuFallbackEnvironment,
          platform: 'win32',
        }
      );
    } catch (error) {
      options.getDiagnostics()?.write('gpu-fallback-persist-failed', {
        errorName: error instanceof Error ? error.name : typeof error,
      });
      return;
    }
    gpuFallbackScheduled = true;
    options.getDiagnostics()?.write('gpu-fallback-engaged', {
      reason,
      exitCode,
      crashesInWindow: decision.crashes.length,
    });
    if (gpuFallbackPromptOpen) return;
    gpuFallbackPromptOpen = true;
    const promptOptions = {
      type: 'warning' as const,
      title: nativeT('Restart EasyHub?'),
      message: nativeT("EasyHub's graphics process has crashed repeatedly."),
      detail: nativeT('Restart with software rendering to keep EasyHub from disrupting video playback in other apps.'),
      buttons: [nativeT('Restart with software rendering'), nativeT('Keep running')],
      defaultId: 0,
      cancelId: 1,
      noLink: true,
    };
    const mainWindow = options.getMainWindow();
    const parent = mainWindow && !mainWindow.isDestroyed() ? mainWindow : null;
    const prompt = parent ? dialog.showMessageBox(parent, promptOptions) : dialog.showMessageBox(promptOptions);
    void prompt
      .then(({ response }) => {
        if (response !== 0 || options.isQuitting()) {
          options.getDiagnostics()?.write('gpu-fallback-restart-deferred');
          return;
        }
        options.getDiagnostics()?.write('gpu-fallback-restart');
        options.noteQuitCause('gpu-fallback-restart');
        options.approveQuit();
        app.relaunch();
        app.quit();
      })
      .catch((error: unknown) => {
        options.getDiagnostics()?.write('gpu-fallback-prompt-failed', {
          errorName: error instanceof Error ? error.name : typeof error,
        });
      })
      .finally(() => {
        gpuFallbackPromptOpen = false;
      });
  };
}

/** Renderer-reported diagnostics, accepted only from this window's main frame:
 *  transcript reads, composer actions and long tasks each have their own
 *  record, and anything else is an error report. */
export function createRendererDiagnosticListener(
  window: BrowserWindow,
  connection: ConnectionIdentity,
  writeBootDiagnostic: (event: string, data: Record<string, unknown>) => void,
  getDiagnostics: () => DesktopDiagnostics | null
): (event: Electron.IpcMainEvent, payload: unknown) => void {
  // Who is speaking comes from the validated sender, merged last, so the renderer's own fields cannot replace it. The window
  // id is the one the relay's `core-link-*` lines carry, so a window's two views of its link join.
  const coreLinkLog = createLinkLog(writeBootDiagnostic, {
    link: 'renderer',
    window: windowIdFor(window.webContents),
    owner: connection.kind === 'local' ? 'local' : 'ssh',
    ownerKey: connectionStorageKey(connection),
  });
  return (event, payload) => {
    if (
      window.isDestroyed() ||
      event.sender !== window.webContents ||
      event.senderFrame !== window.webContents.mainFrame
    )
      return;
    const diagnostics = getDiagnostics();
    const transcriptRead = normalizeTranscriptReadDiagnostic(payload);
    if (transcriptRead) {
      diagnostics?.write('renderer-transcript-read', { ...transcriptRead });
      return;
    }
    const coreLink = normalizeRendererCoreLinkDiagnostic(payload);
    if (coreLink) {
      coreLinkLog(coreLink.event, coreLink.fields);
      return;
    }
    const followRelease = normalizeRendererFollowReleaseDiagnostic(payload);
    if (followRelease) {
      diagnostics?.write('renderer-follow-release', followRelease);
      return;
    }
    const followRearm = normalizeRendererFollowRearmDiagnostic(payload);
    if (followRearm) {
      diagnostics?.write('renderer-follow-rearm', followRearm);
      return;
    }
    const whatsNew = normalizeRendererWhatsNewDiagnostic(payload);
    if (whatsNew) {
      diagnostics?.write('renderer-whats-new', whatsNew);
      return;
    }
    const composerAction = normalizeRendererComposerActionDiagnostic(payload);
    const longTask = composerAction ? null : normalizeRendererLongTaskDiagnostic(payload);
    if (composerAction) {
      diagnostics?.write('renderer-composer-action', composerAction);
    } else if (longTask) {
      diagnostics?.write('renderer-long-task', longTask);
    } else {
      diagnostics?.write('renderer-error', normalizeRendererDiagnostic(payload));
    }
  };
}
