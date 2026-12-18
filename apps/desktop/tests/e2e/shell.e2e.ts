// Group `shell`: launch, empty state, workflow panel and settings. No model provider and no workspace are needed, so
// this group is the cheapest shard. Rows run in order on one launch.
//
// Migrated and verified: B1, W1, A1, W2, W3, W4, SET1.

import { realpath } from 'node:fs/promises';

import type { Locator } from '@playwright/test';

import { expect, test } from './fixtures/app';
import { openRailView, waitForShell } from './helpers/shell';

test.describe.configure({ mode: 'serial' });

/** The slice of the preload bridge this group reads; the renderer's own types are not part of the test project. */
interface DesktopBridge {
  easyhubDesktop: {
    readSettings(): Promise<{ sessionAutoArchiveDays: number }>;
  };
}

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

test('[A1] Empty state shows the watermark logo and no sessions', async ({ page }) => {
  await openRailView(page, 'sessions');
  const sidebar = page.locator('.sidebar[data-state="open"]');
  await expect(sidebar).toContainText('No sessions.');
  await expect(page.locator('.session-row[data-session-id]')).toHaveCount(0);

  const logo = page.locator('.thread-welcome-task .welcome-logo');
  await expect(logo).toBeVisible();
  const watermark = await logo.evaluate((element) => {
    const box = element.getBoundingClientRect();
    const svg = element.querySelector('svg');
    return {
      width: box.width,
      height: box.height,
      opacity: getComputedStyle(element).opacity,
      viewBox: svg?.getAttribute('viewBox') ?? '',
      paths: svg?.querySelectorAll('path').length ?? 0,
      gradients: svg?.querySelectorAll('linearGradient').length ?? 0,
    };
  });
  expect(watermark).toEqual({
    width: 64,
    height: 64,
    opacity: '0.08',
    viewBox: '73 109 366 294',
    paths: 8,
    gradients: 7,
  });
  const preferences = await page.evaluate(() => ({
    theme: localStorage.getItem('easyhub.desktop-theme-preference'),
    language: localStorage.getItem('easyhub.desktop.ui-language.v1'),
  }));
  expect(preferences).toEqual({ theme: 'dark', language: 'en' });
  // Screenshot comparison is left to the reviewer (toHaveScreenshot needs a baseline per OS).
});

test('[W2] Workflow panel lists the lead agent', async ({ page }) => {
  await openRailView(page, 'workflows');
  const sidebar = page.locator('.sidebar[data-state="open"]');
  const lead = sidebar.locator('button[aria-label="Edit Lead"]');
  await lead.scrollIntoViewIfNeeded();
  await expect(lead).toBeVisible();
  await expect(sidebar).toContainText('Lead agent');
  await expect(lead).toContainText('Lead');
});

test('[W3] Workflow panel lists the built-in agents', async ({ page }) => {
  await openRailView(page, 'workflows');
  const sidebar = page.locator('.sidebar[data-state="open"]');
  const maintainer = sidebar.locator('button[aria-label="Edit Maintainer"]');
  await maintainer.scrollIntoViewIfNeeded();
  await expect(sidebar).toContainText('Built-in agents');
  for (const name of ['Web Search', 'Explore', 'Maintainer']) {
    const row = sidebar.locator(`button[aria-label="Edit ${name}"]`);
    await expect(row).toBeVisible();
    await expect(row).toContainText(name);
  }
});

test('[W4] Workflow panel lists the agent roster', async ({ page }) => {
  await openRailView(page, 'workflows');
  const sidebar = page.locator('.sidebar[data-state="open"]');
  const security = sidebar.locator('button[aria-label="Edit Security"]');
  if ((await security.count()) === 0) {
    await sidebar.locator('.session-sidebar-scroll').evaluate((scroller) => {
      scroller.scrollTop = scroller.scrollHeight;
    });
  }
  await security.scrollIntoViewIfNeeded();
  for (const name of ['Worker', 'Heavy Worker', 'Reviewer', 'Advisor', 'Security']) {
    const row = sidebar.locator(`button[aria-label="Edit ${name}"]`);
    await expect(row).toBeVisible();
    await expect(row).toContainText(name);
  }
});

test('[SET1] Auto-archive setting persists 14 days', async ({ page }) => {
  const openSettings = async () => {
    await page.locator('button[aria-label="Open settings"]').click();
    const dialog = page.locator('.easyhub-settings[aria-modal="true"]');
    await expect(dialog).toBeVisible();
    await dialog.getByRole('button', { name: 'General', exact: true }).click();
    return dialog;
  };
  const readArchiveDays = () =>
    page.evaluate(() =>
      (window as unknown as DesktopBridge).easyhubDesktop
        .readSettings()
        .then((settings) => settings.sessionAutoArchiveDays)
    );
  const archiveSelect = (dialog: Locator) =>
    dialog.getByRole('combobox', { name: 'Auto-archive inactive sessions', exact: true });

  const dialog = await openSettings();
  const select = archiveSelect(dialog);
  await expect(select).toBeVisible();
  await select.click();
  await page
    .getByRole('listbox', { name: 'Auto-archive inactive sessions' })
    .getByRole('option', { name: '14 days', exact: true })
    .click();
  await expect(select).toContainText('14 days');
  await expect.poll(readArchiveDays).toBe(14);

  // Round trip: close Settings, reload the renderer and reopen; the value comes back from the core, not the UI cache.
  await dialog.getByRole('button', { name: 'Close settings' }).click();
  await expect(page.locator('.easyhub-settings[aria-modal="true"]')).toHaveCount(0);
  await page.reload();
  await waitForShell(page);
  const reopened = await openSettings();
  await expect(archiveSelect(reopened)).toContainText('14 days');
  await expect.poll(readArchiveDays).toBe(14);
  await reopened.getByRole('button', { name: 'Close settings' }).click();
  await expect(page.locator('.easyhub-settings[aria-modal="true"]')).toHaveCount(0);
});
