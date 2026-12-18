// The launch fixture of the functional tests. A group file's rows share one worker-scoped app launch; every test gets
// its page, a trace chunk (kept only when the test fails) and a failure screenshot. The app's own ready signal is the
// shell DOM (activity rail, sidebar, boot gate gone), never a sleep.

import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { existsSync } from 'node:fs';
import { realpath, rm } from 'node:fs/promises';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';

import { _electron as electron, test as base, expect } from '@playwright/test';
import type { ElectronApplication, Page } from '@playwright/test';

import { createWorkspaceFixture } from '../../../scripts/e2e/fixtures.mjs';
import { createE2eProfile, E2E_ENV, launchSpec, resolveCore } from '../../../scripts/e2e/profile.mjs';
import { waitForShell } from '../helpers/shell';

export { expect };

const FAKE_PROVIDER_SCRIPT = fileURLToPath(
  new URL('../../../scripts/fake-openai-compat-server.mjs', import.meta.url)
);
export const FAKE_PROVIDER_NAME = 'Local fake provider';
export const FAKE_PROVIDER_MODEL = 'deepseek-v4-pro';

interface FakeProviderServer {
  baseURL: string;
  stop(): Promise<void>;
}

interface FakeProviderBridge {
  invokeCapability(request: { capability: string; args?: unknown[] }): Promise<{ value: unknown }>;
  notifyProviderModelsChanged?(origin: string): void;
}

/** Starts the loopback fake provider on a free port before the app launches; it answers every chat turn. */
async function startFakeProvider(): Promise<FakeProviderServer> {
  const child = spawn(process.execPath, [FAKE_PROVIDER_SCRIPT, '--port=0'], {
    stdio: ['ignore', 'pipe', 'inherit'],
  });
  let output = '';
  const baseURL = await new Promise<string>((resolve, reject) => {
    const cleanup = () => {
      child.stdout?.off('data', onData);
      child.off('exit', onExit);
      child.off('error', onError);
    };
    const onData = (chunk: Buffer) => {
      output += chunk.toString('utf8');
      const match = /listening on (http:\/\/127\.0\.0\.1:\d+\/v1)\b/.exec(output);
      if (!match) return;
      cleanup();
      resolve(match[1]);
    };
    const onExit = (code: number | null) => {
      cleanup();
      reject(new Error(`fake provider exited before it was ready (code ${code}): ${output.trim()}`));
    };
    const onError = (error: Error) => {
      cleanup();
      reject(error);
    };
    child.stdout?.on('data', onData);
    child.once('exit', onExit);
    child.once('error', onError);
  });
  return {
    baseURL,
    stop: async () => {
      if (child.exitCode !== null || child.signalCode !== null) return;
      const exited = once(child, 'exit');
      child.kill();
      await exited;
    },
  };
}

/** Registers the launched fake server as a keyless custom provider through the app's settings capability. */
async function registerFakeProvider(page: Page, baseURL: string): Promise<void> {
  const saved = await page.evaluate(
    async ({ url, name, model }) => {
      const bridge = (window as unknown as { easyhubDesktop: FakeProviderBridge }).easyhubDesktop;
      const result = await bridge.invokeCapability({
        capability: 'saveCustomProvider',
        args: [
          {
            schemaVersion: 2,
            name,
            protocol: 'openai-chat',
            baseURL: url,
            auth: 'none',
            media: {},
            modelOverrides: { [model]: { manual: true, supportsImageGeneration: true } },
          },
        ],
      });
      bridge.notifyProviderModelsChanged?.('e2e-fixture');
      return result.value as { id?: unknown; authenticated?: unknown } | null;
    },
    { url: baseURL, name: FAKE_PROVIDER_NAME, model: FAKE_PROVIDER_MODEL }
  );
  if (!saved || typeof saved.id !== 'string' || !saved.id.startsWith('custom-') || saved.authenticated !== true) {
    throw new Error(`fake provider registration failed: ${JSON.stringify(saved)}`);
  }
}

export type E2eMode = 'unpackaged' | 'packaged';

export interface LaunchedApp {
  app: ElectronApplication;
  page: Page;
  mode: E2eMode;
  /** The temporary user-data directory; every store of the app is inside it. */
  profile: string;
  failed: boolean;
}

interface GroupLaunch extends LaunchedApp {
  dispose: () => Promise<void>;
  /** Quit the running app through the bridge, wait for its process to exit, and launch again on the same profile env. */
  relaunch: () => Promise<LaunchedApp>;
}

interface LaunchRecipe {
  spec: ReturnType<typeof launchSpec>;
  env: Record<string, string>;
  fakeProviderBaseURL: string;
}

export interface Workspace {
  root: string;
  helloPath: string;
  subjects: () => string[];
  statusLines: () => string[];
}

interface EvidenceControl {
  suspend(): Promise<void>;
  resume(app: ElectronApplication): Promise<void>;
}

const LAUNCH_TIMEOUT_MS = 120_000;
const APP_QUIT_TIMEOUT_MS = 30_000;
const WINDOW_SIZE = { width: 1124, height: 739 };

function readMode(): E2eMode {
  const mode = process.env[E2E_ENV.mode] ?? 'unpackaged';
  if (mode !== 'unpackaged' && mode !== 'packaged') throw new Error(`${E2E_ENV.mode} must be unpackaged or packaged, got: ${mode}`);
  return mode;
}

function stringEnv(env: Record<string, string | undefined>): Record<string, string> {
  return Object.fromEntries(Object.entries(env).filter((entry): entry is [string, string] => typeof entry[1] === 'string'));
}

async function launchElectron(
  recipe: LaunchRecipe,
  seedPreferences: boolean
): Promise<{ app: ElectronApplication; page: Page }> {
  const { spec, env, fakeProviderBaseURL } = recipe;
  // No recordVideo: Playwright 1.66 video recording leaves the first window at about:blank and
  // domcontentloaded never fires (verified by bisection on macOS: recordVideo on/off flips it).
  // Tracing (screenshots + snapshots) and the failure screenshot are the evidence instead.
  const app = await electron.launch({
    executablePath: spec.executablePath,
    args: spec.args,
    cwd: spec.cwd,
    env,
    timeout: LAUNCH_TIMEOUT_MS,
  });
  try {
    await app.context().tracing.start({ screenshots: true, snapshots: true });
    const page = await app.firstWindow();
    await app.evaluate(({ BrowserWindow }, size) => BrowserWindow.getAllWindows()[0]?.setContentSize(size.width, size.height), WINDOW_SIZE);
    await page.waitForLoadState('domcontentloaded');
    if (seedPreferences) {
      // English and dark make every text assertion independent of the machine's locale and theme.
      await page.evaluate(() => {
        localStorage.setItem('easyhub.desktop.ui-language.v1', 'en');
        localStorage.setItem('easyhub.desktop-theme-preference', 'dark');
      });
      await page.reload();
    }
    await waitForShell(page);
    await registerFakeProvider(page, fakeProviderBaseURL);
    await page.reload();
    await waitForShell(page);
    return { app, page };
  } catch (error) {
    await app.close().catch(() => undefined);
    throw error;
  }
}

function waitForAppExit(app: ElectronApplication): Promise<number | null> {
  const child = app.process();
  if (child.exitCode !== null || child.signalCode !== null) return Promise.resolve(child.exitCode);
  return new Promise<number | null>((resolve, reject) => {
    const timer = setTimeout(() => {
      cleanup();
      reject(new Error(`app did not exit within ${APP_QUIT_TIMEOUT_MS}ms after quit`));
    }, APP_QUIT_TIMEOUT_MS);
    const cleanup = () => {
      clearTimeout(timer);
      child.off('exit', onExit);
      child.off('error', onError);
    };
    const onExit = (code: number | null) => {
      cleanup();
      resolve(code);
    };
    const onError = (error: Error) => {
      cleanup();
      reject(error);
    };
    child.once('exit', onExit);
    child.once('error', onError);
  });
}

async function launchGroup(mode: E2eMode, extraEnv: Record<string, string> = {}): Promise<GroupLaunch> {
  const fakeProvider = await startFakeProvider();
  let disposeProfile: (() => Promise<void>) | null = null;
  try {
    const core = mode === 'unpackaged' ? resolveCore() : '';
    const profile = await createE2eProfile({ mode, core });
    disposeProfile = profile.dispose;
    const recipe: LaunchRecipe = {
      spec: launchSpec({ mode, executable: process.env[E2E_ENV.executable] }),
      env: stringEnv({ ...profile.env, ...extraEnv }),
      fakeProviderBaseURL: fakeProvider.baseURL,
    };
    const { app, page } = await launchElectron(recipe, true);
    const launch: GroupLaunch = {
      app,
      page,
      mode,
      profile: profile.profile,
      failed: false,
      dispose: async () => {
        await fakeProvider.stop();
        await profile.dispose();
      },
      relaunch: async () => {
        const exit = waitForAppExit(launch.app);
        let quitError: unknown = null;
        try {
          await launch.page.evaluate(() => {
            const bridge = (window as unknown as { easyhubDesktop: { quit(): Promise<void> } }).easyhubDesktop;
            return bridge.quit();
          });
        } catch (error) {
          quitError = error;
        }
        let code: number | null;
        try {
          code = await exit;
        } catch (error) {
          throw quitError ?? error;
        }
        if (code !== 0) throw new Error(`app exited with code ${String(code)} after quit`);
        const next = await launchElectron(recipe, false);
        launch.app = next.app;
        launch.page = next.page;
        return launch;
      },
    };
    return launch;
  } catch (error) {
    await fakeProvider.stop();
    await disposeProfile?.();
    throw error;
  }
}

interface ActiveGroup {
  file: string;
  launch: GroupLaunch;
  workspace?: Promise<Workspace>;
}

interface LaunchState {
  current: ActiveGroup | null;
  ensure(file: string, extraEnv: Record<string, string>): Promise<ActiveGroup>;
}

async function closeGroup(group: ActiveGroup | null): Promise<void> {
  if (!group) return;
  const child = group.launch.app.process();
  if (child.exitCode === null && child.signalCode === null) {
    await group.launch.app.close().catch(() => undefined);
  }
  await group.launch.dispose();
}

interface TestFixtures {
  group: ActiveGroup;
  app: ElectronApplication;
  page: Page;
  launched: LaunchedApp;
  relaunch: () => Promise<LaunchedApp>;
  workspace: Workspace;
  evidence: EvidenceControl;
}

interface WorkerFixtures {
  launchState: LaunchState;
  /** Extra environment variables merged over the isolated profile's launch environment. */
  launchEnv: Record<string, string>;
}

export const test = base.extend<TestFixtures, WorkerFixtures>({
  launchEnv: [
    async ({}, use) => {
      await use({});
    },
    { scope: 'worker' },
  ],

  // One app launch per group file. A worker process can carry several files, so each file change retires the
  // previous launch (app, profile and fake provider) before starting the next group's.
  launchState: [
    async ({}, use) => {
      const state: LaunchState = {
        current: null,
        async ensure(file: string, extraEnv: Record<string, string>) {
          if (state.current?.file === file) return state.current;
          await closeGroup(state.current);
          state.current = null;
          state.current = { file, launch: await launchGroup(readMode(), extraEnv) };
          return state.current;
        },
      };
      await use(state);
      await closeGroup(state.current);
      state.current = null;
    },
    { scope: 'worker', timeout: LAUNCH_TIMEOUT_MS + 60_000 },
  ],

  group: async ({ launchState, launchEnv }, use, testInfo) => {
    await use(await launchState.ensure(testInfo.file, launchEnv));
  },

  launched: async ({ group }, use) => {
    await use(group.launch);
  },

  workspace: async ({ group }, use) => {
    // The real path: macOS reaches its temp directory through a symlink (/var -> /private/var). Added under the symlinked
    // name, the Add project dialog ended in "Project is not available." (observed); the canonical path adds cleanly.
    group.workspace ??= createWorkspaceFixture(join(await realpath(group.launch.profile), 'workspace'));
    await use(await group.workspace);
  },

  app: async ({ group }, use) => {
    await use(group.launch.app);
  },

  page: async ({ group }, use) => {
    await use(group.launch.page);
  },

  relaunch: async ({ group, evidence }, use) => {
    await use(async () => {
      await evidence.suspend();
      const relaunched = await group.launch.relaunch();
      await evidence.resume(relaunched.app);
      return relaunched;
    });
  },

  evidence: [
    async ({ group }, use, testInfo) => {
      const chunk: { app: ElectronApplication | null } = { app: null };
      const archived: Array<{ name: string; path: string }> = [];
      const takeChunk = (): ElectronApplication | null => {
        const app = chunk.app;
        chunk.app = null;
        return app;
      };
      const startChunk = async (app: ElectronApplication) => {
        await app.context().tracing.startChunk({ title: testInfo.title });
        chunk.app = app;
      };
      await startChunk(group.launch.app);
      const control: EvidenceControl = {
        // A relaunch closes the app the chunk was recording, so stop it while the app is still alive and keep the file
        // for a failure report. The next chunk is started on the relaunched app by resume().
        async suspend() {
          const app = takeChunk();
          if (!app) return;
          const name = archived.length === 0 ? 'trace-before-relaunch' : `trace-before-relaunch-${archived.length + 1}`;
          const path = testInfo.outputPath(`${name}.zip`);
          await app.context().tracing.stopChunk({ path }).catch(() => undefined);
          if (existsSync(path)) archived.push({ name, path });
        },
        async resume(app) {
          await startChunk(app);
        },
      };
      await use(control);
      if (testInfo.status === testInfo.expectedStatus) {
        const active = takeChunk();
        if (active) await active.context().tracing.stopChunk().catch(() => undefined);
        for (const item of archived) await rm(item.path, { force: true }).catch(() => undefined);
        return;
      }
      group.launch.failed = true;
      const screenshot = testInfo.outputPath('failure.png');
      await group.launch.page.screenshot({ path: screenshot }).catch(() => undefined);
      await testInfo.attach('failure', { path: screenshot, contentType: 'image/png' }).catch(() => undefined);
      const active = takeChunk();
      if (active) {
        const trace = testInfo.outputPath('trace.zip');
        await active.context().tracing.stopChunk({ path: trace }).catch(() => undefined);
        if (existsSync(trace)) await testInfo.attach('trace', { path: trace, contentType: 'application/zip' });
      }
      for (const item of archived) {
        await testInfo.attach(item.name, { path: item.path, contentType: 'application/zip' });
      }
    },
    { auto: true },
  ],
});
