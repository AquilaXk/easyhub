// Group `sessions`: session create, switch, delete, chat turn and goal. Every row needs a model provider. Instead of a
// real account, each row points a custom provider at scripts/fake-openai-compat-server.mjs (loopback, canned replies),
// so the rows run the same on any machine and never spend quota.
//
// Rows share state in this order: S1 creates session A, S2 adds session B and switches, S3 deletes B, C1 sends one more
// turn, GS1 starts a goal.

import type { Page } from '@playwright/test';

import { expect, FAKE_PROVIDER_NAME, test } from './fixtures/app';

test.describe.configure({ mode: 'serial' });

const PROMPT_A = 'Reply with the word OK and nothing else.';
const PROMPT_B = 'Reply with OK.';
const FAKE_REPLY_START = 'Scripted reply';
const FAKE_REPLY_END = 'A closing line after the code block.';

let sessionAId = '';
let sessionBId = '';

async function chooseFakeModel(page: Page): Promise<void> {
  await page.locator('.session-rail-model button:visible').first().click();
  await page.locator('.route-sheet .route-sheet-row').filter({ hasText: /^Model/ }).click();
  const catalog = page.locator('.model-catalog-panel:visible');
  await expect(catalog).toBeVisible();
  const group = catalog.locator('.model-group--provider').filter({ hasText: FAKE_PROVIDER_NAME });
  await expect(group).toBeVisible();
  await group.locator('.model-option-row').first().click();
  await expect(catalog).not.toBeVisible();
}

async function sendPrompt(page: Page, text: string): Promise<void> {
  const textarea = page.locator('textarea[aria-label="Write a message"]:visible');
  await expect(textarea).toBeEnabled();
  await textarea.fill(text);
  const send = page.getByRole('button', { name: 'Send message', exact: true });
  await expect(send).toBeEnabled();
  await send.click();
}

function visibleTranscript(page: Page) {
  return page.locator('.transcript:visible');
}

async function newTask(page: Page): Promise<void> {
  await page.locator('button.session-panel-action.session-new-task').click();
}

test('[S1] Create a session and get a reply', async ({ page }) => {
  await newTask(page);
  await chooseFakeModel(page);
  await sendPrompt(page, PROMPT_A);

  const rows = page.locator('.session-row[data-session-id]');
  await expect(rows).toHaveCount(1);
  sessionAId = (await rows.first().getAttribute('data-session-id')) ?? '';
  expect(sessionAId).not.toBe('');

  const transcript = visibleTranscript(page);
  await expect(transcript.locator('article.message.user')).toContainText(PROMPT_A);
  const reply = transcript.locator('article.message.assistant').last();
  await expect(reply).toContainText(FAKE_REPLY_START);
  await expect(reply).toContainText(FAKE_REPLY_END);
  await expect(reply).not.toHaveClass(/\bstreaming\b/);
});

test('[S2] Switch between two sessions', async ({ page }) => {
  await newTask(page);
  await chooseFakeModel(page);
  await sendPrompt(page, PROMPT_B);

  const rows = page.locator('.session-row[data-session-id]');
  await expect(rows).toHaveCount(2);
  const reply = visibleTranscript(page).locator('article.message.assistant').last();
  await expect(reply).toContainText(FAKE_REPLY_END);
  await expect(reply).not.toHaveClass(/\bstreaming\b/);
  const ids = await rows.evaluateAll((elements) =>
    elements.map((element) => element.getAttribute('data-session-id') ?? '')
  );
  sessionBId = ids.find((id) => id && id !== sessionAId) ?? '';
  expect(sessionBId).not.toBe('');

  // Session B is the open transcript now: click A and the transcript follows the row.
  await page.locator(`.session-row[data-session-id="${sessionAId}"] .session-row-main`).click();
  const transcript = visibleTranscript(page);
  await expect(transcript.locator('article.message.user')).toContainText(PROMPT_A);
  await expect(transcript).not.toContainText(PROMPT_B);

  await page.locator(`.session-row[data-session-id="${sessionBId}"] .session-row-main`).click();
  await expect(transcript.locator('article.message.user')).toContainText(PROMPT_B);
  await expect(transcript).not.toContainText(PROMPT_A);
});

test('[S3] Delete a session from its context menu', async ({ page }) => {
  const rowB = page.locator(`.session-row[data-session-id="${sessionBId}"]`);
  await expect(rowB).toBeVisible();
  await rowB.click({ button: 'right' });
  await page.getByRole('menuitem', { name: 'Delete', exact: true }).click();
  await expect(rowB).toHaveClass(/\bconfirming-delete\b/);
  await rowB.locator('.session-row-delete-confirm').click();
  await expect(rowB).toHaveCount(0);
  await expect(page.locator(`.session-row[data-session-id="${sessionAId}"]`)).toBeVisible();
});

test('[C1] Chat turn replies in an existing session', async ({ page }) => {
  await page.locator(`.session-row[data-session-id="${sessionAId}"] .session-row-main`).click();
  const transcript = visibleTranscript(page);
  await expect(transcript.locator('article.message.user')).toContainText(PROMPT_A);
  const replies = transcript.locator('article.message.assistant');
  await expect(replies).toHaveCount(1);

  await sendPrompt(page, PROMPT_B);
  await expect(replies).toHaveCount(2);
  const reply = replies.last();
  await expect(reply).toContainText(FAKE_REPLY_START);
  await expect(reply).toContainText(FAKE_REPLY_END);
  await expect(reply).not.toHaveClass(/\bstreaming\b/);
});

test('[GS1] Set a goal on a new task', async ({ page }) => {
  await newTask(page);
  await chooseFakeModel(page);
  await page.getByRole('button', { name: 'Add to message', exact: true }).click();
  await page
    .getByRole('menuitem')
    .filter({ hasText: 'Set a goal' })
    .click();

  const dialog = page.getByRole('dialog', { name: 'Set a goal' });
  await expect(dialog).toBeVisible();
  await dialog.getByLabel('Goal objective').fill('Smoke test goal');
  await dialog.getByRole('button', { name: 'Start goal', exact: true }).click();
  await expect(dialog).toHaveCount(0);

  // The session panel owns the Goal section while it is open; hide it so the composer shows the Goal island.
  await page.getByRole('button', { name: 'Hide session panel', exact: true }).click();
  const island = page.locator('.session-goal-island:visible');
  await expect(island).toBeVisible();
  await expect(island.locator('.session-goal-trigger')).toHaveAttribute('aria-label', /Smoke test goal/);
  await island.locator('.session-goal-trigger').click();
  await expect(island.locator('.session-goal-details')).toBeVisible();
  await expect(island.locator('.session-goal-details')).toContainText('Smoke test goal');

  // Leave no turn running behind the finished group.
  const stop = page.getByRole('button', { name: 'Stop generation', exact: true });
  await expect(stop).toBeVisible();
  await stop.click();
});
