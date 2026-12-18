// Bot-creation helpers shared by the group files. The launch fixture registers the fake provider, so a bot dialog
// with models to choose cannot save until a model is picked.

import { expect } from '@playwright/test';
import type { Locator, Page } from '@playwright/test';

import { FAKE_PROVIDER_NAME } from '../fixtures/app';
import { openRailView } from './shell';

/** Picks the fixture's fake provider model in an open bot dialog's Model picker sheet. */
export async function chooseFakeModelInDialog(page: Page, dialog: Locator): Promise<void> {
  await dialog.getByRole('button', { name: 'Model', exact: true }).click();
  const sheet = page.locator('.route-sheet:visible');
  await expect(sheet).toBeVisible();
  await sheet.locator('.route-sheet-row').filter({ hasText: /^Model/ }).click();
  const catalog = page.locator('.model-catalog-panel:visible');
  await expect(catalog).toBeVisible();
  const group = catalog.locator('.model-group--provider').filter({ hasText: FAKE_PROVIDER_NAME });
  await expect(group).toBeVisible();
  await group.locator('.model-option-row').first().click();
  await expect(catalog).not.toBeVisible();
}

/** Opens the Bots view and creates the representative bot on the fake provider's model. */
export async function createRepresentativeBot(page: Page): Promise<void> {
  await openRailView(page, 'agents');
  await page.getByRole('button', { name: 'Create representative bot' }).first().click();
  const dialog = page.getByRole('dialog', { name: 'Create representative bot' });
  await chooseFakeModelInDialog(page, dialog);
  await dialog.getByRole('button', { name: 'Create', exact: true }).click();
  await expect(dialog).toHaveCount(0);
  await expect(page.getByRole('button', { name: 'Close Mixy', exact: true })).toBeVisible();
}
