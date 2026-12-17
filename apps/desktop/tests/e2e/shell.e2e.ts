// Group `shell`: launch, empty state, workflow panel and settings. No model provider and no workspace are needed, so
// this group is the cheapest shard. Rows run in order on one launch.
//
// Migrated and verified: B1, W1. Scaffolded (test.fixme, pattern in the comment): A1, W2, W3, W4, SET1.

import { realpath } from 'node:fs/promises';

import { expect, test } from './fixtures/app';
import { openRailView } from './helpers/shell';

test.describe.configure({ mode: 'serial' });

test('[B1] App launches into an isolated profile', async ({ app, page, launched }) => {
  // main process: the app reports where it stores data, whether it is packaged, and that a window exists
  const info = await app.evaluate(({ app: electronApp, BrowserWindow }) => ({
    packaged: electronApp.isPackaged,
    userData: electronApp.getPath('userData'),
    windows: BrowserWindow.getAllWindows().length,
  }));
  expect(info.packaged).toBe(launched.mode === 'packaged');
  // The test must never touch a real profile: userData is the temporary directory the fixture made.
  expect(await realpath(info.userData)).toBe(await realpath(launched.profile));
  expect(info.windows).toBeGreaterThanOrEqual(1);

  // renderer: the shell shows its rail and the session sidebar
  await expect(page.locator('.activity-rail')).toBeVisible();
  await expect(page.locator('body')).toContainText('Sessions');
  await expect(page.locator('body')).toContainText('New task');
});

test('[W1] Workflow panel lists the work rules', async ({ page }) => {
  await openRailView(page, 'workflows');
  const sidebar = page.locator('.sidebar[data-state="open"]');
  await expect(sidebar).toContainText('Built-in agents');
  await expect(sidebar).toContainText('Work rules');
  await expect(sidebar).toContainText('Default');
});

test.fixme('[A1] Empty state shows the watermark logo and no sessions', async () => {
  // pattern: openRailView('sessions'); page.evaluate on .welcome-logo: 64x64 box, computed opacity 0.08, svg viewBox
  //   '73 109 366 294', 8 paths, 7 linearGradient; zero '.session-row[data-session-id]'; localStorage theme dark, language en.
  // stubs: none. fixtures: none. Screenshot comparison is left to the reviewer (toHaveScreenshot needs a baseline per OS).
});

test.fixme('[W2] Workflow panel lists the lead agent', async () => {
  // pattern: as W1; scroll button[aria-label="Edit Lead"] into view; expect sidebar text 'Lead agent' and 'Lead'.
  // stubs: none. fixtures: none.
});

test.fixme('[W3] Workflow panel lists the built-in agents', async () => {
  // pattern: as W1; scroll button[aria-label="Edit Maintainer"] into view; expect 'Web Search', 'Explore', 'Maintainer'.
  // stubs: none. fixtures: none.
});

test.fixme('[W4] Workflow panel lists the agent roster', async () => {
  // pattern: as W1; scroll button[aria-label="Edit Security"] into view (fallback: scroll '.schedules-scroll' to the end);
  //   expect 'Worker', 'Heavy Worker', 'Reviewer', 'Advisor', 'Security'.
  // stubs: none. fixtures: none.
});

test.fixme('[SET1] Auto-archive setting persists 14 days', async () => {
  // pattern: click button[aria-label="Open settings"]; General; open the auto-archive select; choose '14 days';
  //   expect(await page.evaluate(() => window.easyhubDesktop.readSettings())).toMatchObject({ sessionAutoArchiveDays: 14 }).
  // stubs: none. fixtures: none.
});
