import { app, shell } from 'electron';
import { readFile, unlink } from 'node:fs/promises';
import { join } from 'node:path';

import { writeJsonAtomicAsync } from '../../../../src/runtime/shared/atomic-file.mjs';
import type { DesktopUpdaterState } from '../shared/contract';
import { flushEditorBackups } from './editor-backup-flush';
import { primeMacCodeSignature } from './macos-code-signature';
import {
  createUpdaterController,
  startUnattendedInstall,
  type AutoUpdatePreference,
  type UpdaterReadyRecord,
} from './updater-controller';
import { createCoreUpdateGate, ctlWaitExit } from './updater-core';
import { normalizeUpdaterDevFeed } from './updater-feed';
import {
  isAllowedReleaseDownloadUrl,
  macReleaseDownloadUrl,
  resolveMacUpdaterArch,
  verifyFileSha512,
  verifyMacUpdateInfoForArch,
} from './updater-mac';

const UPDATE_CHECK_INTERVAL_MS = 10 * 60 * 1000;

let controller: ReturnType<typeof createUpdaterController> | undefined;
let checkInterval: NodeJS.Timeout | undefined;
let startPromise: Promise<void> | undefined;
let state: DesktopUpdaterState = { status: 'disabled' };
const listeners = new Set<(state: DesktopUpdaterState) => void>();

type UpdaterLog = (message: string, data?: Readonly<Record<string, unknown>>) => void;

function publish(next: DesktopUpdaterState): void {
  state = next;
  listeners.forEach((listener) => {
    listener(state);
  });
}

function readyPersistence(filePath: string) {
  return {
    async get(): Promise<UpdaterReadyRecord | undefined> {
      try {
        const value = JSON.parse(await readFile(filePath, 'utf8')) as Partial<UpdaterReadyRecord>;
        return typeof value.version === 'string' && value.version ? { version: value.version } : undefined;
      } catch (error) {
        if ((error as NodeJS.ErrnoException).code !== 'ENOENT' && !(error instanceof SyntaxError)) throw error;
        return undefined;
      }
    },
    async set(value: UpdaterReadyRecord): Promise<void> {
      await writeJsonAtomicAsync(filePath, value, { compact: true });
    },
    async clear(): Promise<void> {
      await unlink(filePath).catch((error: NodeJS.ErrnoException) => {
        if (error.code !== 'ENOENT') throw error;
      });
    },
  };
}

export const desktopUpdater = {
  getState: (): DesktopUpdaterState => state,
  subscribe(listener: (state: DesktopUpdaterState) => void): () => void {
    listeners.add(listener);
    listener(state);
    return () => listeners.delete(listener);
  },
  check(): Promise<DesktopUpdaterState> {
    return controller?.check() ?? Promise.resolve(state);
  },
  async install(confirmed = false): Promise<void> {
    if (!controller) throw new Error('Desktop updates are unavailable in this build.');
    await controller.install({ confirmed });
  },
  /** True (and the state says why) when an unconfirmed install would be held back. */
  async confirmBusy(): Promise<boolean> {
    return (await controller?.confirmBusy()) ?? false;
  },
};

/** `stop` disposes the app's own resources after the local core has exited. */
export function startAutoUpdater(
  stop: () => Promise<void>,
  readAutoUpdate: () => Promise<AutoUpdatePreference>,
  report?: UpdaterLog
): void {
  if (controller || checkInterval || startPromise) return;
  if (!app.isPackaged || process.env.ELECTRON_RENDERER_URL) {
    // Dev/unpackaged builds silently disable updates; the state is already
    // published to the Settings UI. A console.info here leaks into whatever
    // terminal launched the app and reads like an in-app message.
    publish({ status: 'disabled' });
    return;
  }

  publish({ status: 'idle' });
  const automaticAllowed = async (): Promise<AutoUpdatePreference> => {
    try {
      return await readAutoUpdate();
    } catch (error) {
      report?.('automatic update preference unavailable', {
        error: error instanceof Error ? error.message : String(error),
      });
      return undefined;
    }
  };
  startPromise = (async () => {
    // Keep the import off the critical Electron bootstrap module evaluation,
    // while starting the updater immediately after app.whenReady().
    const { autoUpdater } = await import('electron-updater');
    autoUpdater.channel = 'latest';
    autoUpdater.allowPrerelease = false;
    autoUpdater.allowDowngrade = false;
    autoUpdater.autoDownload = false;
    autoUpdater.autoInstallEvent = 'manual';
    // Public GitHub release assets redirect across origins without custom auth headers.
    autoUpdater.crossOriginHeaders = () => [];
    // The packaged dev loop serves artifacts on 127.0.0.1. Never let an
    // inherited environment redirect the shipping updater to a remote feed.
    const requestedDevFeed = String(process.env.EASYHUB_UPDATER_DEV_FEED || '').trim();
    const devFeed = normalizeUpdaterDevFeed(requestedDevFeed);
    if (requestedDevFeed && !devFeed) {
      console.warn('EasyHub ignored a non-loopback updater dev feed.');
    }
    // The updater's lines reach the launching terminal only in the loopback dev loop, whose smoke reads them
    // (scripts/linux-update-smoke.mjs); a shipped app keeps them in its diagnostics alone.
    autoUpdater.logger = devFeed ? console : null;
    if (devFeed) {
      autoUpdater.allowPrerelease = true;
      autoUpdater.allowDowngrade = true;
      autoUpdater.setFeedURL({ provider: 'generic', url: devFeed });
      console.info('EasyHub updater dev feed:', devFeed);
    }
    // Nobody is sitting in Settings to press Install during an automated loop.
    const devAutoInstall = Boolean(devFeed) && process.env.EASYHUB_UPDATER_DEV_AUTO_INSTALL === '1';
    const runningUnderARM64Translation = Boolean(
      (app as { runningUnderARM64Translation?: boolean }).runningUnderARM64Translation
    );
    const macArch = resolveMacUpdaterArch({
      platform: process.platform,
      arch: process.arch,
      runningUnderARM64Translation,
    });
    if (macArch === 'arm64' && runningUnderARM64Translation) {
      report?.('updater pinned arm64 under Rosetta translation', { processArch: process.arch, targetArch: macArch });
    }
    const macSignature =
      process.platform === 'darwin'
        ? await primeMacCodeSignature({
            platform: process.platform,
            isPackaged: app.isPackaged,
            execPath: process.execPath,
          })
        : 'signed';
    const unsignedMacManualOnly = process.platform === 'darwin' && !devFeed && macSignature !== 'signed';
    if (unsignedMacManualOnly) {
      report?.('updater using manual download fallback for unsigned macOS build', {
        signature: macSignature,
        targetArch: macArch,
      });
    }
    controller = createUpdaterController({
      enabled: true,
      currentVersion: app.getVersion(),
      service: autoUpdater,
      persistence: readyPersistence(join(app.getPath('userData'), 'updater-ready.json')),
      stop,
      flushEditorBackups,
      verifyUpdateInfo: macArch
        ? (updateInfo) => {
            verifyMacUpdateInfoForArch(updateInfo, macArch);
          }
        : undefined,
      verifyDownloadedFiles: macArch
        ? async (downloaded, updateInfo) => {
            const expected = verifyMacUpdateInfoForArch(updateInfo, macArch);
            const files = [downloaded.updateFile, downloaded.packageFile].filter(
              (entry): entry is string => typeof entry === 'string' && entry.length > 0
            );
            const zipFile = files.find((filePath) => filePath.toLowerCase().endsWith('.zip'));
            if (!zipFile) {
              throw new Error(`Downloaded ${macArch} update archive path is missing for sha512 verification.`);
            }
            const ok = await verifyFileSha512(zipFile, expected.sha512);
            if (!ok) {
              throw new Error(`Downloaded ${macArch} update archive failed sha512 verification.`);
            }
          }
        : undefined,
      manualDownloadOnly: unsignedMacManualOnly,
      manualDownloadUrlForVersion: macReleaseDownloadUrl,
      openManualDownload: async (url) => {
        if (!isAllowedReleaseDownloadUrl(url)) {
          throw new Error('Refused to open an unverified release download URL.');
        }
        await shell.openExternal(url);
      },
      restartApp() {
        app.relaunch();
        app.exit(0);
      },
      automaticAllowed,
      // The packaged app's own core (extraResources `core/`) reports the old core's exit.
      core: createCoreUpdateGate({
        waitExit: ctlWaitExit(
          join(process.resourcesPath, 'core', process.platform === 'win32' ? 'easyhubd.exe' : 'easyhubd')
        ),
      }),
      log(message, data) {
        if (devFeed) console.info(`EasyHub ${message}`, data ?? '');
        report?.(message, data as Readonly<Record<string, unknown>> | undefined);
      },
    });
    controller.subscribe((next) => {
      if (devFeed) console.info('EasyHub updater status:', next);
      report?.('updater state', next);
      publish(next);
    });
    // Never confirmed: an inherited env var must not override the
    // running-work hold, so a busy loop run waits and retries.
    const stopUnattendedInstall = devAutoInstall
      ? startUnattendedInstall(controller, {
          allowed: automaticAllowed,
          log(message, data) {
            console.warn(`EasyHub ${message}`, data ?? '');
            report?.(message, data as Readonly<Record<string, unknown>> | undefined);
          },
        })
      : undefined;
    const startup = controller.start();
    checkInterval = setInterval(() => {
      void controller?.check(true);
    }, UPDATE_CHECK_INTERVAL_MS);
    checkInterval.unref();
    app.once('will-quit', () => {
      if (checkInterval) clearInterval(checkInterval);
      checkInterval = undefined;
      stopUnattendedInstall?.();
    });
    await startup;
  })().catch((error) => {
    // Missing or unreachable publish metadata must never delay application startup.
    console.warn('EasyHub auto-update initialization skipped:', error);
    report?.('updater initialization skipped', {
      error: error instanceof Error ? error.message : String(error),
    });
    publish({ status: 'error', message: error instanceof Error ? error.message : String(error) });
  });
}
