// Page helpers shared by the group files: waiting for the shell, opening a rail view, the command palette.
// Selectors come from the renderer's own class names and `data-*` hooks; nothing here sleeps.

import { expect } from '@playwright/test';
import type { Page } from '@playwright/test';

export type RailView =
  | 'sessions'
  | 'agents'
  | 'schedules'
  | 'workflows'
  | 'projects'
  | 'extensions'
  | 'skills'
  | 'source-control'
  | 'webhooks'
  | 'studio'
  | 'browser'
  | 'terminal'
  | 'pull-requests'
  | 'search';

/** The label a view has in the rail's "More" menu, for views the rail does not show directly. */
const MORE_MENU_LABEL: Record<RailView, string> = {
  sessions: 'Sessions',
  agents: 'Bots',
  schedules: 'Schedules',
  workflows: 'Workflow',
  projects: 'Projects',
  extensions: 'Extensions',
  skills: 'Skills',
  'source-control': 'Source Control',
  webhooks: 'Webhooks',
  studio: 'Studio',
  browser: 'Browser Use',
  terminal: 'Terminal',
  'pull-requests': 'GitHub',
  search: 'Search',
};

const SHELL_TIMEOUT_MS = 90_000;

/** The shell is ready when the rail and sidebar are shown and the boot gate has neither its booting nor handoff state. */
export async function waitForShell(page: Page): Promise<void> {
  await expect(page.locator('.activity-rail')).toBeVisible({ timeout: SHELL_TIMEOUT_MS });
  // The app renders one <aside class="sidebar"> per side view; only the open one is shown.
  await expect(page.locator('.sidebar[data-state="open"]')).toBeVisible({ timeout: SHELL_TIMEOUT_MS });
  await expect(page.locator('.desktop-boot-gate.is-booting')).toHaveCount(0, { timeout: SHELL_TIMEOUT_MS });
  await expect(page.locator('.desktop-boot-gate[data-brand-handoff]')).toHaveCount(0, { timeout: SHELL_TIMEOUT_MS });
}

/** Opens a view from the activity rail, through the More menu when the rail has no button for it at this width.
 *  Clicking the view that is already showing would fold the drawer, so an open view is left alone. */
export async function openRailView(page: Page, view: RailView): Promise<void> {
  const direct = page.locator(`.activity-rail [data-side-view="${view}"]:visible`).first();
  if ((await direct.count()) > 0) {
    if ((await direct.getAttribute('aria-current')) !== 'page') await direct.click();
    return;
  }
  await page.locator('.activity-rail [data-activity-more]:visible').first().click();
  const item = page.getByRole('menuitem', { name: MORE_MENU_LABEL[view], exact: true });
  if ((await item.getAttribute('aria-current')) === 'page') {
    await page.keyboard.press('Escape');
    return;
  }
  await item.click();
}
