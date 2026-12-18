// Group `bots`: bots, a group room and a schedule. SW2 makes the bots, the rest reuse them, so the order matters:
// SW2, SW3, SW1, SCH1 by data (the matrix keeps the original run order SW1, SW2, SW3, SCH1).
//
// Migrated and verified: SW2, SW3, SW1, SCH1.

import { expect, test } from './fixtures/app';
import { chooseFakeModelInDialog, createRepresentativeBot } from './helpers/bots';
import { openRailView } from './helpers/shell';

test.describe.configure({ mode: 'serial' });

const TESTER_BOT = 'Tester Bot';
const TEST_ROOM = 'Test Room';
const SCHEDULE_NAME = 'Functional daily test';

test('[SW2] Add the representative bot and a second bot', async ({ page }) => {
  await createRepresentativeBot(page);

  await openRailView(page, 'agents');
  await page.getByRole('button', { name: 'New bot or group room', exact: true }).click();
  await page.getByRole('menuitem', { name: 'New bot', exact: true }).click();
  const dialog = page.getByRole('dialog', { name: 'New bot' });
  await expect(dialog).toBeVisible();
  await dialog.getByLabel('Bot name').fill(TESTER_BOT);
  await chooseFakeModelInDialog(page, dialog);
  await dialog.getByRole('button', { name: 'Create', exact: true }).click();
  await expect(dialog).toHaveCount(0);

  await openRailView(page, 'agents');
  const rows = page.locator('.agent-chat-row[data-kind="contact"]');
  await expect(rows).toHaveCount(2);
  await expect(rows.getByRole('button', { name: 'Mixy', exact: true })).toBeVisible();
  await expect(rows.getByRole('button', { name: TESTER_BOT, exact: true })).toBeVisible();
});

test('[SW3] Open a bot profile', async ({ page }) => {
  await openRailView(page, 'agents');
  const row = page
    .locator('.agent-chat-row[data-kind="contact"]')
    .filter({ has: page.getByRole('button', { name: TESTER_BOT, exact: true }) });
  await row.getByRole('button', { name: TESTER_BOT, exact: true }).click();

  const conversation = page.locator('.conversation').filter({ hasText: TESTER_BOT }).first();
  await expect(conversation).toBeVisible();
  // The row opens the bot's thread; the pane dock's Profile toggle shows its profile beside the conversation.
  const dockToggles = page.getByRole('group', { name: 'Utility panel' });
  await dockToggles.getByRole('button', { name: 'Profile', exact: true }).click();
  const profile = page.locator('.agent-profile:visible');
  await expect(profile).toBeVisible();
  await expect(profile.locator('.agent-profile-name')).toHaveText(TESTER_BOT);
  await expect(page.getByRole('dialog')).toHaveCount(0);
  await expect(page.locator('.mx-toast[data-tone="error"]')).toHaveCount(0);
  await expect(page.locator('.agent-profile [role="alert"]')).toHaveCount(0);
});

test('[SW1] Create a group room with two bots', async ({ page }) => {
  await openRailView(page, 'agents');
  await page.getByRole('button', { name: 'New bot or group room', exact: true }).click();
  await page.getByRole('menuitem', { name: 'New group room', exact: true }).click();
  const dialog = page.getByRole('dialog', { name: 'New group room' });
  await expect(dialog).toBeVisible();
  await dialog.getByLabel('Room name').fill(TEST_ROOM);
  const picks = dialog.locator('.agent-room-pick');
  await picks.filter({ hasText: 'Mixy' }).click();
  await picks.filter({ hasText: TESTER_BOT }).click();
  await expect(picks.filter({ hasText: 'Mixy' })).toHaveAttribute('aria-pressed', 'true');
  await expect(picks.filter({ hasText: TESTER_BOT })).toHaveAttribute('aria-pressed', 'true');
  await dialog.getByRole('button', { name: 'Create', exact: true }).click();
  await expect(dialog).toHaveCount(0);

  const conversation = page.locator('.conversation').filter({ hasText: TEST_ROOM }).first();
  await expect(conversation).toBeVisible();
  await expect(conversation).toContainText('Mixy');
  await expect(conversation).toContainText(TESTER_BOT);

  await openRailView(page, 'agents');
  const roomRow = page.locator('.agent-chat-row[data-agent-room]').filter({ hasText: TEST_ROOM });
  await expect(roomRow).toBeVisible();
  await expect(roomRow.getByRole('button')).toHaveAccessibleName(`${TEST_ROOM}, 2 members`);
});

test('[SCH1] Create a schedule', async ({ page }) => {
  await openRailView(page, 'schedules');
  await page.getByRole('button', { name: 'New schedule', exact: true }).click();
  const dialog = page.getByRole('dialog', { name: 'Create scheduled task' });
  await expect(dialog).toBeVisible();
  await dialog.locator('input[name="schedule-name"]').fill(SCHEDULE_NAME);
  await dialog.getByLabel('Schedule instructions').fill(SCHEDULE_NAME);

  const botPicker = dialog.getByRole('combobox', { name: 'Schedule bot' });
  await botPicker.click();
  const botOptions = page.getByRole('listbox', { name: 'Schedule bot' });
  await botOptions.getByRole('option').filter({ hasText: /^Mixy$/ }).click();
  await expect(botPicker).toContainText('Mixy');

  await dialog.getByRole('button', { name: 'Save', exact: true }).click();
  await expect(dialog).toHaveCount(0);
  const row = page.locator('.schedules-pane .routines-row').filter({ hasText: SCHEDULE_NAME });
  await expect(row).toBeVisible();
  await expect(row).toContainText('Mixy');
});
