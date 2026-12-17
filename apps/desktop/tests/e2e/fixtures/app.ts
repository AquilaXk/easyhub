// The launch fixture of the functional tests. A group file's rows share one worker-scoped app launch; every test gets
// its page, a trace chunk (kept only when the test fails) and a failure screenshot. The app's own ready signal is the
// shell DOM (activity rail, sidebar, boot gate gone), never a sleep.

import { realpath } from 'node:fs/promises';
import { join } from 'node:path';

import { _electron as electron, test as base, expect } from '@playwright/test';
import type { ElectronApplication, Page } from '@playwright/test';

import { createWorkspaceFixture } from '../../../scripts/e2e/fixtures.mjs';
import { createE2eProfile, E2E_ENV, launchSpec, resolveCore } from '../../../scripts/e2e/profile.mjs';
import { waitForShell } from '../helpers/shell';

export { expect };

export type E2eMode = 'unpackaged' | 'packaged';

export interface LaunchedApp {
  app: ElectronApplication;
  page: Page;
  mode: E2eMode;
  /** The temporary user-data directory; every store of the app is inside it. */
  profile: string;
  failed: boolean;
}

export interface Workspace {
  root: string;
  helloPath: string;
  subjects: () => string[];
  statusLines: () => string[];
}

const LAUNCH_TIMEOUT_MS = 120_000;
const WINDOW_SIZE = { width: 1124, height: 739 };

function readMode(): E2eMode {
  const mode = process.env[E2E_ENV.mode] ?? 'unpackaged';
  if (mode !== 'unpackaged' && mode !== 'packaged') throw new Error(`${E2E_ENV.mode} must be unpackaged or packaged, got: ${mode}`);
  return mode;
}

function stringEnv(env: Record<string, string | undefined>): Record<string, string> {
  return Object.fromEntries(Object.entries(env).filter((entry): entry is [string, string] => typeof entry[1] === 'string'));
}

async function launchApp(mode: E2eMode): Promise<LaunchedApp & { dispose: () => Promise<void> }> {
  const core = mode === 'unpackaged' ? resolveCore() : '';
  const profile = await createE2eProfile({ mode, core });
  try {
    const spec = launchSpec({ mode, executable: process.env[E2E_ENV.executable] });
    // No recordVideo: Playwright 1.66 video recording leaves the first window at about:blank and
    // domcontentloaded never fires (verified by bisection on macOS: recordVideo on/off flips it).
    // Tracing (screenshots + snapshots) and the failure screenshot are the evidence instead.
    const app = await electron.launch({
      executablePath: spec.executablePath,
      args: spec.args,
      cwd: spec.cwd,
      env: stringEnv(profile.env),
      timeout: LAUNCH_TIMEOUT_MS,
    });
    await app.context().tracing.start({ screenshots: true, snapshots: true });
    const page = await app.firstWindow();
    await app.evaluate(({ BrowserWindow }, size) => BrowserWindow.getAllWindows()[0]?.setContentSize(size.width, size.height), WINDOW_SIZE);
    // English and dark make every text assertion independent of the machine's locale and theme.
    await page.waitForLoadState('domcontentloaded');
    await page.evaluate(() => {
      localStorage.setItem('easyhub.desktop.ui-language.v1', 'en');
      localStorage.setItem('easyhub.desktop-theme-preference', 'dark');
    });
    await page.reload();
    await waitForShell(page);
    return { app, page, mode, profile: profile.profile, failed: false, dispose: profile.dispose };
  } catch (error) {
    await profile.dispose();
    throw error;
  }
}

interface TestFixtures {
  app: ElectronApplication;
  page: Page;
  evidence: void;
}

interface WorkerFixtures {
  launched: LaunchedApp;
  workspace: Workspace;
}

export const test = base.extend<TestFixtures, WorkerFixtures>({
  launched: [
    async ({}, use) => {
      const { dispose, ...launched } = await launchApp(readMode());
      await use(launched);
      await launched.app.close();
      await dispose();
    },
    { scope: 'worker', timeout: LAUNCH_TIMEOUT_MS + 60_000 },
  ],

  workspace: [
    async ({ launched }, use) => {
      // The real path: macOS reaches its temp directory through a symlink (/var -> /private/var). Added under the symlinked
      // name, the Add project dialog ended in "Project is not available." (observed); the canonical path adds cleanly.
      await use(await createWorkspaceFixture(join(await realpath(launched.profile), 'workspace')));
    },
    { scope: 'worker' },
  ],

  app: async ({ launched }, use) => {
    await use(launched.app);
  },

  page: async ({ launched }, use) => {
    await use(launched.page);
  },

  evidence: [
    async ({ launched }, use, testInfo) => {
      await launched.app.context().tracing.startChunk({ title: testInfo.title });
      await use();
      if (testInfo.status === testInfo.expectedStatus) {
        await launched.app.context().tracing.stopChunk();
        return;
      }
      launched.failed = true;
      const screenshot = testInfo.outputPath('failure.png');
      await launched.page.screenshot({ path: screenshot }).catch(() => undefined);
      await testInfo.attach('failure', { path: screenshot, contentType: 'image/png' }).catch(() => undefined);
      const trace = testInfo.outputPath('trace.zip');
      await launched.app.context().tracing.stopChunk({ path: trace });
      await testInfo.attach('trace', { path: trace, contentType: 'application/zip' });
    },
    { auto: true },
  ],
});
