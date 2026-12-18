// Group `integrations`: webhooks, remote access, browser, computer use and media generation. Rows are independent of
// each other; they only share the launch.
//
// Migrated and verified: WH1, R1, BR1, CT1, IMG1.
// CT1 is tagged os-surface: the readiness API is checked here, the real OS permission prompts are a manual checklist.

import { createHmac } from 'node:crypto';

import type { Locator, Page } from '@playwright/test';

import { startLoopbackPage } from '../../scripts/e2e/fixtures.mjs';
import { createRepresentativeBot } from './helpers/bots';
import { expect, FAKE_PROVIDER_MODEL, FAKE_PROVIDER_NAME, test } from './fixtures/app';
import { openRailView, waitForShell } from './helpers/shell';

test.describe.configure({ mode: 'serial' });

/** The slice of the preload bridge this group reads; the renderer's own types are not part of the test project. */
interface DesktopBridge {
  easyhubDesktop: {
    readSettings(): Promise<{
      browserInstalled?: boolean;
      browserControl?: boolean;
      computerInstalled?: boolean;
      computerControl?: boolean;
    }>;
    computerReadiness(): Promise<{
      platform: string;
      screen_capture: string;
      accessibility: string;
      input: string;
    }>;
    getRemoteAccessInfo(options?: { activate?: boolean }): Promise<Record<string, unknown> | null>;
    getRemoteAccessSettings(): Promise<Record<string, unknown>>;
    invokeCapability(request: { capability: string; args?: unknown[] }): Promise<{ value: unknown }>;
  };
}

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

async function openBuiltInFeature(page: Page, title: string): Promise<Locator> {
  await openRailView(page, 'extensions');
  await page.getByRole('button', { name: title, exact: true }).first().click();
  const dialog = page.getByRole('dialog', { name: title });
  await expect(dialog).toBeVisible();
  return dialog;
}

async function readSettings(page: Page) {
  return page.evaluate(() => (window as unknown as DesktopBridge).easyhubDesktop.readSettings());
}

test('[WH1] Create a webhook and deliver to it', async ({ page }) => {
  // Webhooks belong to a bot; the representative bot on the fake provider model owns the new webhook.
  await createRepresentativeBot(page);
  await openRailView(page, 'webhooks');
  await page.getByRole('button', { name: 'New webhook', exact: true }).click();
  const dialog = page.getByRole('dialog', { name: 'Create webhook' });
  await expect(dialog).toBeVisible();

  // Product behaviour shown by the dialog: the name field caps input at 64 characters and explains its role in the URL.
  const nameInput = dialog.locator('input[name="webhook-name"]');
  await expect(nameInput).toHaveAttribute('maxlength', '64');
  await expect(nameInput.locator('xpath=ancestor::label').locator('small')).toHaveText(
    'Used in the endpoint URL and webhook lists.'
  );
  await nameInput.fill('functional-test-hook');

  // With EASYHUB_RELAY_URL=off the endpoint URL has no public base: the dialog shows its relay-off placeholder, and the
  // signing secret is minted up front for a local delivery.
  const connection = dialog.getByLabel('Connection details');
  const codes = connection.locator('code');
  await expect(codes.first()).toHaveText('URL appears once the runtime connects to the relay');
  const secret = ((await codes.nth(1).textContent()) ?? '').trim();
  expect(secret).toMatch(/^[0-9a-f]{48}$/);
  await dialog.locator('textarea[name="webhook-instructions"]').fill('Record the functional test event.');
  await dialog.getByRole('button', { name: 'Save', exact: true }).click();
  await expect(dialog).toHaveCount(0);

  const row = () =>
    page.locator('.sidebar[data-state="open"] .routines-row').filter({ hasText: 'functional-test-hook' });
  await expect(row()).toBeVisible();
  await expect(row().locator('.routines-sub')).toContainText('No events');

  // The receiver listens on loopback on the configured port even with the relay off; read it from the app's setup.
  const setup = await page.evaluate(async () => {
    const result = await (window as unknown as DesktopBridge).easyhubDesktop.invokeCapability({
      capability: 'getChannelSetup',
      args: [],
    });
    return result.value as { webhook?: { port?: number } };
  });
  const port = setup.webhook?.port;
  expect(typeof port).toBe('number');

  const body = JSON.stringify({ action: 'opened', issue: { number: 1, title: 'Functional test delivery' } });
  const signature = createHmac('sha256', secret).update(body).digest('hex');
  await expect
    .poll(
      async () => {
        try {
          const response = await fetch(`http://127.0.0.1:${port}/webhook/functional-test-hook`, {
            method: 'POST',
            headers: {
              'content-type': 'application/json',
              'x-github-event': 'issues',
              'x-hub-signature-256': `sha256=${signature}`,
            },
            body,
          });
          return response.status;
        } catch {
          return 0;
        }
      },
      { timeout: 30_000 }
    )
    .toBe(202);

  // The delivery is stored in the core; reload the renderer so the sidebar re-reads the channel setup snapshot.
  await page.reload();
  await waitForShell(page);
  await openRailView(page, 'webhooks');
  await expect(row()).toBeVisible();
  await expect(row().locator('.routines-sub')).not.toContainText('No events');
  await expect(row().locator('.routines-sub')).toContainText(/this minute|\d+ minutes? ago/);
});

test('[R1] Remote access settings toggle', async ({ page }) => {
  await page.locator('button[aria-label="Open settings"]').click();
  const settings = page.locator('.easyhub-settings[aria-modal="true"]');
  await expect(settings).toBeVisible();
  await settings.getByRole('button', { name: 'Connection', exact: true }).click();

  const toggle = settings.getByLabel('Use this PC from other devices');
  await expect(toggle).toBeVisible();
  // A fresh install starts switched off; the relay URL is off in the fixture.
  await expect(toggle).not.toBeChecked();
  await expect(settings).toContainText('Off. Connected devices can’t use this PC for now.');
  const offInfo = await page.evaluate(() =>
    (window as unknown as DesktopBridge).easyhubDesktop.getRemoteAccessInfo()
  );
  expect(offInfo).toBeNull();

  // Real click on: the switch flips, the locale follows, and no working relay connection is asserted.
  await toggle.locator('xpath=..').click();
  await expect(toggle).toBeChecked();
  await expect(settings).toContainText('Phones, browsers and other PCs can connect.');
  await expect
    .poll(() =>
      page.evaluate(async () => {
        const value = await (window as unknown as DesktopBridge).easyhubDesktop.getRemoteAccessSettings();
        return value.enabled;
      })
    )
    .toBe(true);
  const onInfo = await page.evaluate(() =>
    (window as unknown as DesktopBridge).easyhubDesktop.getRemoteAccessInfo()
  );
  expect(onInfo).toBeNull();

  // The open pairing dialog is observe-only with no relay: it shows its waiting state and closes without pairing.
  const connect = settings.getByRole('button', { name: 'Connect a device', exact: true });
  await expect(connect).toBeEnabled();
  await connect.click();
  const pairDialog = settings.getByRole('dialog', { name: 'Connect a device' });
  await expect(pairDialog).toBeVisible();
  // Off relay observed state only: the phone QR stays in its loading placeholder and no pairing code arrives.
  await expect(pairDialog.locator('.conn-qr--loading')).toBeVisible();
  await expect(pairDialog.locator('.conn-qr svg')).toHaveCount(0);
  await expect(pairDialog.locator('.conn-code-tile--loading')).toHaveAttribute('aria-label', 'Getting a code…');
  const dialogInfo = await page.evaluate(() =>
    (window as unknown as DesktopBridge).easyhubDesktop.getRemoteAccessInfo()
  );
  expect(dialogInfo).toBeNull();
  await page.keyboard.press('Escape');
  await expect(pairDialog).toHaveCount(0);

  // Restore off for the rows after this one; the explicit off descriptor is what getRemoteAccessInfo answers then.
  await toggle.locator('xpath=..').click();
  await expect(toggle).not.toBeChecked();
  await expect
    .poll(() =>
      page.evaluate(async () => {
        const value = await (window as unknown as DesktopBridge).easyhubDesktop.getRemoteAccessSettings();
        return value.enabled;
      })
    )
    .toBe(false);
  const restoredInfo = await page.evaluate(() =>
    (window as unknown as DesktopBridge).easyhubDesktop.getRemoteAccessInfo()
  );
  expect(restoredInfo).toMatchObject({
    enabled: false,
    relayBrowserUrl: '',
    relayBrowserQrSvg: '',
    relayAppQrSvg: '',
    relayConnectUrl: '',
    clients: [],
  });
  await settings.getByRole('button', { name: 'Close settings', exact: true }).click();
  await expect(settings).toHaveCount(0);
});

test('[IMG1] Generate an image in Studio', async ({ page }) => {
  // The launch fixture registers the loopback fake provider as a keyless custom media provider
  // flagged for image generation; its Images routes return canned-png.
  await openRailView(page, 'studio');
  const composer = page.locator('.studio-composer');
  await expect(composer).toBeVisible();

  // The generation model label names the custom provider's flagged model.
  const modelTrigger = page.getByRole('button', { name: 'Generation model', exact: true });
  await expect(modelTrigger).toContainText(FAKE_PROVIDER_MODEL);

  await composer.getByRole('textbox', { name: 'Generation prompt', exact: true }).fill('A small red circle');
  const generate = page.locator('button[aria-label="Generate"]:visible').first();
  await expect(generate).toBeEnabled({ timeout: 30_000 });
  await generate.click();

  // One result tile appears once the fake provider's canned image is stored.
  await expect(page.locator('.studio-results .studio-tile').first()).toBeVisible({ timeout: 30_000 });
});

test('[BR1] Browser Use opens a local page', async ({ app, page }) => {
  const loopback = await startLoopbackPage();
  try {
    const dialog = await openBuiltInFeature(page, 'Browser Use');
    await dialog.getByRole('button', { name: 'Install Browser Use', exact: true }).click();
    await expect
      .poll(async () => {
        const saved = await readSettings(page);
        return { installed: saved.browserInstalled === true, control: saved.browserControl === true };
      })
      .toEqual({ installed: true, control: true });
    await dialog.getByRole('button', { name: 'Close', exact: true }).click();
    await expect(dialog).toHaveCount(0);

    // Open a session (new task on the fake provider) so the pane owns a session for its browser dock.
    await openRailView(page, 'sessions');
    await page.locator('button.session-panel-action.session-new-task').click();
    await chooseFakeModel(page);
    const textarea = page.locator('textarea[aria-label="Write a message"]:visible');
    await expect(textarea).toBeEnabled();
    await textarea.fill('Reply with OK.');
    await page.getByRole('button', { name: 'Send message', exact: true }).click();
    await expect(page.locator('.session-row[data-session-id]').first()).toBeVisible();
    const transcript = page.locator('.transcript:visible');
    const reply = transcript.locator('article.message.assistant').last();
    await expect(reply).toContainText('Scripted reply');
    await expect(reply).not.toHaveClass(/\bstreaming\b/);

    // Toggle the session's browser dock on through its pane toggle.
    const browserToggle = page.locator('.pane-dock-toggles button[data-view="browser"]').first();
    await expect(browserToggle).toBeVisible();
    await browserToggle.click();

    const address = page.locator('input[aria-label="Address bar"]:visible').first();
    await expect(address).toBeVisible();
    await address.fill(loopback.url);
    await address.press('Enter');

    await expect.poll(() => loopback.requests.some((request) => request.url === '/'), { timeout: 30_000 }).toBe(true);

    // The page is its own WebContents: read it through its target in the main process, not the shell's locators.
    const guest = () =>
      app.evaluate(
        async ({ webContents }, target) => {
          const pageContents = webContents
            .getAllWebContents()
            .find((contents) => !contents.isDestroyed() && contents.getURL().startsWith(target));
          if (!pageContents) return null;
          return {
            url: pageContents.getURL(),
            title: pageContents.getTitle(),
            documentTitle: await pageContents.executeJavaScript('document.title'),
          };
        },
        loopback.url
      );
    await expect.poll(async () => (await guest())?.title ?? '', { timeout: 30_000 }).toBe(loopback.title);
    expect(await guest()).toEqual({
      url: loopback.url,
      title: loopback.title,
      documentTitle: loopback.title,
    });

    // The dock tab shows the page title.
    const dockTab = page.locator('.session-browser-surface-container .browser-tab-select').filter({
      hasText: loopback.title,
    });
    await expect(dockTab.first()).toBeVisible();
    await expect(dockTab.first()).toContainText(loopback.title);
  } finally {
    await loopback.close();
  }
});

test('[CT1] Computer Use installs and reports readiness', async ({ page }) => {
  const dialog = await openBuiltInFeature(page, 'Computer Use');
  await dialog.getByRole('button', { name: 'Install Computer Use', exact: true }).click();
  await expect
    .poll(async () => {
      const saved = await readSettings(page);
      return { installed: saved.computerInstalled === true, control: saved.computerControl === true };
    })
    .toEqual({ installed: true, control: true });

  const readiness = await page.evaluate(() =>
    (window as unknown as DesktopBridge).easyhubDesktop.computerReadiness()
  );
  expect(readiness.platform).toBe(process.platform);
  expect(typeof readiness.screen_capture).toBe('string');
  expect(typeof readiness.accessibility).toBe('string');
  expect(typeof readiness.input).toBe('string');
  expect(readiness.screen_capture.length).toBeGreaterThan(0);
  expect(readiness.accessibility.length).toBeGreaterThan(0);
  expect(readiness.input.length).toBeGreaterThan(0);

  // No agent-driven desktop action and no OS permission prompt clicks: those stay on the manual os-surface checklist.
  await dialog.getByRole('button', { name: 'Close', exact: true }).click();
  await expect(dialog).toHaveCount(0);
});
