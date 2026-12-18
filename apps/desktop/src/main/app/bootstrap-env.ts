import { existsSync } from 'node:fs';
import * as nodeModule from 'node:module';
import { constants as osConstants, setPriority } from 'node:os';
import { join } from 'node:path';
import { app } from 'electron';
import { setForegroundLeaseLibrary } from '../computer/backend/foreground-lock-host';
import { type GpuFallbackEnvironment, readActiveGpuFallbackMarker } from '../gpu-recovery';
import { loginShellOverrides, readLoginShellEnvironment, withHomebrewPath } from '../login-shell-environment';
import { installSyncSpawnDiagnostics } from '../sync-spawn-diagnostics';
import { micaLibraryPath } from '../window-mica';

interface PostLockBootstrapResult {
  readonly bundledNativeToolKinds: string[];
  readonly gpuFallbackEnvironment: GpuFallbackEnvironment;
  readonly gpuFallbackMarker: ReturnType<typeof readActiveGpuFallbackMarker>;
  readonly softwareRenderingThisLaunch: boolean;
}

/** Enables V8 compile cache on best-effort basis for faster dynamic imports. */
export function enableMainCompileCache(): void {
  try {
    (nodeModule as { enableCompileCache?: () => unknown }).enableCompileCache?.();
  } catch {
    /* launch-speed optimization only */
  }
}

/** Polls for a quit-request file when the desktop window is held hidden in start checks. */
export function watchHiddenWindowQuitFile(desktopUserData: string, noteQuitCause: (cause: string) => void): void {
  const quitRequest = join(desktopUserData, 'quit-request');
  const quitPoll = setInterval(() => {
    if (!existsSync(quitRequest)) return;
    clearInterval(quitPoll);
    noteQuitCause('quit-request-file');
    app.quit();
  }, 250);
  quitPoll.unref();
}

/** Configures bundled native tool paths, foreground lease library, GPU fallback switches, Chromium flags, priority, and perf diagnostics. */
export function initializePostLockBootstrap(executableSuffix: string): PostLockBootstrapResult {
  /** The kinds of native tool a bundled copy serves in this build: the core removes the copies an earlier version cached in the profile. */
  const bundledNativeToolKinds: string[] = [];
  if (app.isPackaged) {
    const nativeToolsDir = join(process.resourcesPath, 'native-tools');
    const graphPath = join(nativeToolsDir, `easyhub-graph${executableSuffix}`);
    const nativeOverrides = [
      { kind: 'graph', names: ['EASYHUB_GRAPH_BIN', 'EASYHUB_SEARCH_SERVER_BIN'], path: graphPath },
      {
        kind: 'patch',
        names: ['EASYHUB_PATCH_NATIVE_BIN'],
        path: join(nativeToolsDir, `easyhub-patch${executableSuffix}`),
      },
      {
        kind: 'spawn',
        names: ['EASYHUB_SPAWN_SERVER_BIN'],
        path: join(nativeToolsDir, `easyhub-spawn${executableSuffix}`),
      },
    ];
    for (const { kind, names, path } of nativeOverrides) {
      if (!existsSync(path)) continue;
      for (const name of names) {
        if (!process.env[name]) process.env[name] = path;
      }
      if (names.every((name) => process.env[name] === path)) bundledNativeToolKinds.push(kind);
    }
  }

  // The foreground-lease owner (easyhub_window.node, the same module as Mica) is loaded from here before the first lease
  // ask (host/computer-lease.ts, computer/host/powershell-host.ts). Windows only.
  if (process.platform === 'win32') {
    setForegroundLeaseLibrary(
      micaLibraryPath({ isPackaged: app.isPackaged, resourcesPath: process.resourcesPath, appPath: app.getAppPath() })
    );
  }

  const gpuFallbackEnvironment: GpuFallbackEnvironment = {
    appVersion: app.getVersion(),
    electronVersion: process.versions.electron || '',
    platform: process.platform,
  };
  const gpuFallbackMarker = readActiveGpuFallbackMarker(app.getPath('userData'), gpuFallbackEnvironment);
  const softwareRenderingThisLaunch = Boolean(gpuFallbackMarker);
  if (softwareRenderingThisLaunch) {
    // Electron requires this before app.whenReady(). The marker is scoped to the
    // exact app/Electron build, so an upgrade gets a fresh hardware-GPU attempt.
    app.disableHardwareAcceleration();
    app.commandLine.appendSwitch('disable-gpu');
  }

  // Chromium's native occlusion tracking can leave a restored Windows window occluded: document.hidden stays true and
  // requestAnimationFrame never fires.
  if (process.platform === 'win32') {
    app.commandLine.appendSwitch('disable-features', 'CalculateNativeWinOcclusion');
  }

  const configuredRendererHeapMb = Number(process.env.EASYHUB_RENDERER_HEAP_MB);
  const rendererHeapMb =
    Number.isFinite(configuredRendererHeapMb) && configuredRendererHeapMb >= 0
      ? Math.floor(configuredRendererHeapMb)
      : 0;
  if (rendererHeapMb > 0) {
    app.commandLine.appendSwitch('js-flags', `--max-old-space-size=${rendererHeapMb}`);
  }

  // Shell/agent launchers may themselves run below normal priority. The desktop
  // chrome must not inherit that class: keep main at normal while the service
  // explicitly lowers only the compute tree that should yield to the UI.
  try {
    setPriority(0, osConstants.priority.PRIORITY_NORMAL);
  } catch (error) {
    console.warn('EasyHub desktop main could not restore normal process priority:', error);
  }

  const acceptanceDebugPort = process.argv
    .find((argument) => argument.startsWith('--remote-debugging-port='))
    ?.slice('--remote-debugging-port='.length);
  if (acceptanceDebugPort && /^\d+$/.test(acceptanceDebugPort)) {
    app.commandLine.appendSwitch('remote-debugging-address', '127.0.0.1');
    app.commandLine.appendSwitch('remote-debugging-port', acceptanceDebugPort);
  }

  if (process.env.EASYHUB_DESKTOP_PERF === '1') installSyncSpawnDiagnostics(() => app.getPath('userData'));

  return {
    bundledNativeToolKinds,
    gpuFallbackEnvironment,
    gpuFallbackMarker,
    softwareRenderingThisLaunch,
  };
}

/** Adopt the user's login-shell environment (macOS/Linux GUI launches lack
 *  it) before the daemon, which inherits process.env at spawn, exists. */
export function adoptLoginShellEnvironment(
  writeBootDiagnostic: (event: string, data: Record<string, unknown>) => void
): Promise<void> {
  // An isolated test profile supplies its own environment; reading the user's login shell would replace PATH and
  // import shell-exported secrets into the launch.
  if (process.env.EASYHUB_DISABLE_LOGIN_SHELL_ENV === '1') return Promise.resolve();
  const startedAt = Date.now();
  return readLoginShellEnvironment().then(({ environment, failures }) => {
    const overrides = environment ? loginShellOverrides(process.env, environment) : {};
    Object.assign(process.env, overrides);
    if (process.platform === 'win32') return;
    let homebrewPathAdded: string[] = [];
    if (process.platform === 'darwin') {
      const homebrew = withHomebrewPath(process.env.PATH);
      if (homebrew.added.length) process.env.PATH = homebrew.path;
      homebrewPathAdded = homebrew.added;
    }
    writeBootDiagnostic('login-shell-environment', {
      durationMs: Date.now() - startedAt,
      adopted: Boolean(environment),
      changedCount: Object.keys(overrides).length,
      homebrewPathAdded,
      failures,
    });
  });
}
