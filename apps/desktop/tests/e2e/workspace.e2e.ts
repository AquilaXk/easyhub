// Group `workspace`: editor, terminal, git, GitHub status and Office/PDF in one project folder. The folder is the git
// fixture of fixtures.mjs (`hello.md` and `notes.txt` committed on main); the rows share it and run in this order:
// E1 edits and saves hello.md, so G1 finds exactly that one change to review and commit.
//
// Migrated and verified: E1, T1, G1, GH1, O1.

import { copyFile, mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { delimiter, join } from 'node:path';

import { HELLO_AFTER, HELLO_BEFORE, createCannedFiles } from '../../scripts/e2e/fixtures.mjs';
import { expect, test as base } from './fixtures/app';
import { createRepresentativeBot } from './helpers/bots';
import { stubOpenDialog } from './helpers/dialogs';
import { openRailView } from './helpers/shell';

base.describe.configure({ mode: 'serial' });

/** The slice of the preload bridge this group reads; the renderer's own types are not part of the test project. */
interface DesktopBridge {
  easyhubDesktop: {
    listProjects(): Promise<{ path: string }[]>;
    githubCliStatus(): Promise<{ installed?: boolean; authenticated?: boolean; login?: string; version?: string }>;
    subscribeTermData?(listener: (event: { data?: string }) => void): () => void;
  };
}

type GhStubMode = 'signed-out' | 'signed-in';

interface GhStub {
  dir: string;
  setMode(mode: GhStubMode): Promise<void>;
  invocations(): Promise<string>;
}

function shellQuote(value: string): string {
  return `'${value.replace(/'/g, `'\\''`)}'`;
}

/** A worker-scoped `gh` shim first on the launch PATH from the start: startup probes never reach the real CLI. */
const ghStubFixture: [({}: {}, use: (value: GhStub) => Promise<void>) => Promise<void>, { scope: 'worker' }] = [
  async ({}, use) => {
    const dir = await mkdtemp(join(tmpdir(), 'easyhub-e2e-gh-'));
    const modeFile = join(dir, 'mode');
    const logFile = join(dir, 'invocations.log');
    await writeFile(modeFile, 'signed-out\n');
    const script = `#!/bin/sh
mode="$(cat ${shellQuote(modeFile)} 2>/dev/null)"
printf '%s %s\\n' "$mode" "$*" >> ${shellQuote(logFile)}
if [ "$1" = "--version" ]; then
  echo "gh version 2.81.0 (2026-01-01)"
  exit 0
fi
if [ "$1" = "auth" ] && [ "$2" = "status" ]; then
  if [ "$mode" = "signed-in" ]; then
    echo "Logged in to github.com account e2e-stub (oauth_token)"
    exit 0
  fi
  echo "You are not logged into any GitHub hosts. Run gh auth login to authenticate." >&2
  exit 1
fi
if [ "$1" = "api" ] && [ "$2" = "user" ]; then
  if [ "$mode" = "signed-in" ]; then
    echo '{"login":"e2e-stub","name":"E2E Stub","email":"stub@example.invalid"}'
    exit 0
  fi
  exit 1
fi
echo "gh stub: unexpected arguments: $*" >&2
exit 2
`;
    await writeFile(join(dir, 'gh'), script, { mode: 0o755 });
    try {
      await use({
        dir,
        setMode: async (mode) => {
          await writeFile(modeFile, `${mode}\n`);
        },
        invocations: async () => {
          try {
            return await readFile(logFile, 'utf8');
          } catch {
            return '';
          }
        },
      });
    } finally {
      await rm(dir, { recursive: true, force: true });
    }
  },
  { scope: 'worker' },
];

export const test = base.extend<{}, { ghStub: GhStub; launchEnv: Record<string, string> }>({
  ghStub: ghStubFixture,
  launchEnv: [
    async ({ ghStub }, use) => {
      const pathKey = Object.keys(process.env).find((key) => key.toLowerCase() === 'path') ?? 'PATH';
      await use({ [pathKey]: `${ghStub.dir}${delimiter}${process.env[pathKey] ?? ''}` });
    },
    { scope: 'worker' },
  ],
});

/** The file as the app wrote it, line endings normalised: the editor keeps the platform's own. */
async function readLf(path: string): Promise<string> {
  return (await readFile(path, 'utf8')).replace(/\r\n/g, '\n');
}

async function openThroughQuickOpen(page: import('@playwright/test').Page, query: string, name: string) {
  await page.keyboard.press('Control+P');
  const quickOpen = page.getByRole('dialog', { name: 'Quick Open' });
  await quickOpen.getByRole('textbox', { name: 'Quick Open' }).fill(query);
  await quickOpen.getByRole('option').filter({ hasText: name }).first().click();
}

test('[E1] Edit a Markdown file in the editor and save it', async ({ app, page, workspace }) => {
  expect(await readLf(workspace.helloPath)).toBe(HELLO_BEFORE);

  // dialog stub: "Browse…" in the Add project dialog would open the OS folder chooser; it answers with the fixture folder.
  const restoreDialog = await stubOpenDialog(app, [workspace.root]);
  try {
    await openRailView(page, 'projects');
    await page.getByRole('button', { name: 'Add project' }).click();
    const addDialog = page.getByRole('dialog', { name: 'Add project' });
    await addDialog.getByRole('button', { name: 'Browse…' }).click();
    await expect(addDialog.locator('.projects-folder-row code')).toContainText(workspace.root);
    await addDialog.getByRole('button', { name: 'Add', exact: true }).click();
    await expect(addDialog).toHaveCount(0);
  } finally {
    await restoreDialog();
  }
  // renderer + bridge: the project is registered with the app, under its real path
  const projects = await page.evaluate(() => (window as unknown as DesktopBridge).easyhubDesktop.listProjects());
  expect(projects.map((project) => project.path)).toContain(workspace.root);

  // quick open searches the files of the task's project, so the new task is put into the project through the Info panel
  await openRailView(page, 'sessions');
  await page.getByRole('combobox', { name: 'Project' }).click();
  await page.getByRole('option', { name: 'workspace', exact: true }).click();
  await expect(page.getByRole('combobox', { name: 'Project' })).toContainText('workspace');

  // quick open: Go to File finds hello.md inside the project
  await page.keyboard.press('Control+P');
  const quickOpen = page.getByRole('dialog', { name: 'Quick Open' });
  await quickOpen.getByRole('textbox', { name: 'Quick Open' }).fill('hello.md');
  await quickOpen.getByRole('option').filter({ hasText: 'hello.md' }).first().click();

  // the editor opens a Markdown file in Preview; the Source view is the Monaco editor
  await page.getByRole('radio', { name: 'Source', exact: true }).click();
  await expect(page.getByRole('radio', { name: 'Source', exact: true })).toBeChecked();
  const monaco = page.locator('.monaco-editor').first();
  await expect(monaco).toContainText('Before the test.');

  // real typing path: focus the editor, select everything, replace it. Select-all is Cmd+A on macOS and Ctrl+A elsewhere
  // (Ctrl+A moves the cursor to the line start in a macOS text editor).
  await monaco.locator('.view-lines').click();
  await page.keyboard.press('ControlOrMeta+A');
  await page.keyboard.insertText(HELLO_AFTER);
  await expect(monaco).toContainText('Saved from the functional test.');
  expect(await readLf(workspace.helloPath)).toBe(HELLO_BEFORE); // not on disk before the save

  // command palette: Save
  await page.keyboard.press('Control+Shift+P');
  const palette = page.getByRole('dialog', { name: 'Command Palette' });
  await palette.getByRole('textbox', { name: 'Command Palette' }).fill('Save');
  await palette.getByRole('option').filter({ hasText: /^FileSave(?! All)/ }).first().click();

  // the disk is the evidence: the saved file, and git sees exactly this one change
  await expect.poll(() => readLf(workspace.helloPath), { timeout: 20_000 }).toBe(HELLO_AFTER);
  expect(workspace.statusLines()).toEqual([' M hello.md']);
});

test('[T1] Open a terminal and run a command', async ({ page }) => {
  // The terminal is a session-owned surface; create the representative bot (on the fake provider's model) to give the
  // focused pane a session, then return to hello.md afterwards.
  await createRepresentativeBot(page);

  await page.keyboard.press('Control+Shift+P');
  const palette = page.getByRole('dialog', { name: 'Command Palette' });
  await palette.getByRole('textbox', { name: 'Command Palette' }).fill('Create New Terminal');
  await palette.getByRole('option').filter({ hasText: 'Create New Terminal' }).first().click();
  await expect(palette).toHaveCount(0);

  const modelPicker = page.getByRole('dialog', { name: 'Select model' });
  const input = page.locator('.xterm-helper-textarea').first();
  await expect(input).toBeAttached();
  const marker = 'EASYHUB_E2E_TERMINAL_OK';
  // xterm renders on a WebGL canvas, so read the transcript from the terminal data feed the pane consumes.
  await page.evaluate(() => {
    const host = window as unknown as DesktopBridge & { __e2eTermData?: string; __e2eTermOff?: () => void };
    host.__e2eTermData = '';
    host.__e2eTermOff = host.easyhubDesktop.subscribeTermData?.((event) => {
      host.__e2eTermData += event.data ?? '';
    });
  });
  // The input textarea exists before the PTY is ready; wait for the pane's own pty-ready stage before sending keys.
  await expect
    .poll(
      () =>
        page.evaluate(() => {
          type BootMetric = { surface?: string; stage?: string; details?: string };
          const metrics = (window as unknown as { __easyhubBootMetrics?: BootMetric[] }).__easyhubBootMetrics;
          return metrics?.some(
            (entry) => entry.surface === 'terminal' && entry.stage === 'data' && entry.details === 'pty-ready'
          );
        }),
      { timeout: 20_000 }
    )
    .toBe(true);
  // A no-model home thread may offer its model picker over the pane. Wait for one of the two legal post-open states
  // (the picker or the focused terminal input) instead of sampling visibility once, then close the picker if it won.
  await input.focus();
  let postOpen = '';
  await expect
    .poll(
      async () => {
        if (await modelPicker.isVisible()) {
          postOpen = 'model-picker';
          return postOpen;
        }
        const focused = await input.evaluate((element) => element === document.activeElement).catch(() => false);
        if (focused) postOpen = 'terminal';
        return postOpen;
      },
      { timeout: 20_000 }
    )
    .not.toBe('');
  if (postOpen === 'model-picker') {
    await page.keyboard.press('Escape');
    await expect(modelPicker).toHaveCount(0);
    await input.focus();
  }
  await expect(input).toBeFocused();
  await page.keyboard.insertText(`echo ${marker}`);
  await page.keyboard.press('Enter');

  await expect
    .poll(
      async () => {
        const data = await page.evaluate(() => (window as unknown as { __e2eTermData?: string }).__e2eTermData ?? '');
        return data.split('\n').some((line) => line.trim() === marker);
      },
      { timeout: 20_000 }
    )
    .toBe(true);

  await page.evaluate(() => {
    const host = window as unknown as { __e2eTermOff?: () => void; __e2eTermData?: string };
    host.__e2eTermOff?.();
    delete host.__e2eTermOff;
    delete host.__e2eTermData;
  });

  // Leave the editor tab E1 opened as the active one for the rows that follow.
  await page
    .getByRole('navigation', { name: 'Open tabs' })
    .getByRole('button', { name: 'hello.md', exact: true })
    .click();
  await expect(page.getByRole('radio', { name: 'Source', exact: true })).toBeChecked();
});

test('[G1] Review a change in source control and commit it', async ({ page, workspace }) => {
  expect(await readLf(workspace.helloPath)).toBe(HELLO_AFTER);

  await openRailView(page, 'source-control');
  const openChanges = page.getByRole('button', { name: 'Open changes hello.md', exact: true });
  await expect(openChanges).toBeVisible();
  await openChanges.click();

  const diff = page.locator('.sidebar-diff-column .workspace-git-diff');
  await expect(diff).toBeVisible();
  await expect(diff).toContainText('Working Tree Changes');
  await expect(diff).toContainText('Saved from the functional test.');

  const summary = 'Update hello from functional test';
  const summaryInput = page.locator('.dock-scm-commit-summary');
  await expect(summaryInput).toBeVisible();
  await summaryInput.fill(summary);
  const commitButton = page.locator('.dock-scm-commit-button');
  await expect(commitButton).toBeEnabled();
  await commitButton.click();

  await expect.poll(() => workspace.subjects()[0], { timeout: 20_000 }).toBe(summary);
  expect(workspace.statusLines()).toEqual([]);
});

test('[GH1] GitHub integration reports its sign-in state', async ({ page, ghStub }) => {
  await ghStub.setMode('signed-out');
  await openRailView(page, 'extensions');
  const gitRow = page.getByRole('button', { name: 'Git & GitHub', exact: true });
  await gitRow.click();

  const dialog = page.getByRole('dialog', { name: 'Git & GitHub' });
  await expect(dialog).toBeVisible();
  await expect(dialog).toContainText('GitHub CLI');
  await expect(dialog).toContainText('Not connected');
  await expect(dialog).toContainText('gh 2.81.0');
  await expect(dialog.getByRole('button', { name: 'Connect', exact: true })).toBeVisible();
  await expect(dialog.getByRole('button', { name: 'Disconnect', exact: true })).toHaveCount(0);

  const signedOut = await page.evaluate(() =>
    (window as unknown as DesktopBridge).easyhubDesktop.githubCliStatus()
  );
  expect(signedOut).toMatchObject({ installed: true, authenticated: false, version: '2.81.0' });

  await ghStub.setMode('signed-in');
  await dialog.getByRole('button', { name: 'Close', exact: true }).click();
  await expect(dialog).toHaveCount(0);
  await gitRow.click();

  const signedInDialog = page.getByRole('dialog', { name: 'Git & GitHub' });
  await expect(signedInDialog).toBeVisible();
  await expect(signedInDialog).toContainText('Connected');
  await expect(signedInDialog).toContainText(/e2e-stub|E2E Stub/);
  await expect(signedInDialog.getByRole('button', { name: 'Disconnect', exact: true })).toBeVisible();
  await expect(signedInDialog.getByRole('button', { name: 'Connect', exact: true })).toHaveCount(0);

  const signedIn = await page.evaluate(() =>
    (window as unknown as DesktopBridge).easyhubDesktop.githubCliStatus()
  );
  expect(signedIn).toMatchObject({ installed: true, authenticated: true, login: 'e2e-stub', version: '2.81.0' });

  const calls = await ghStub.invocations();
  expect(calls).toContain('signed-out auth status');
  expect(calls).toContain('signed-in auth status');
  await signedInDialog.getByRole('button', { name: 'Close', exact: true }).click();
});

test('[O1] Open a PDF and an Office file', async ({ page, workspace, launched }) => {
  const fixtures = await createCannedFiles(join(launched.profile, 'office'));
  await copyFile(fixtures.pdf, join(workspace.root, 'sample.pdf'));
  await copyFile(fixtures.docx, join(workspace.root, 'sample.docx'));

  await openThroughQuickOpen(page, 'sample.pdf', 'sample.pdf');
  const documentPane = page.locator('.editor-pane-document');
  await expect(documentPane).toBeVisible();
  await expect(documentPane.locator('.editor-pane-document-page')).toHaveCount(1);
  const pageImage = documentPane.locator('[data-page="1"] img');
  await expect(pageImage).toBeVisible();
  await expect(pageImage).toHaveAttribute('alt', 'Preview page 1');
  await expect(pageImage).toHaveAttribute('src', /^data:image\/png;base64,/);
  await expect
    .poll(() => pageImage.evaluate((image: HTMLImageElement) => image.complete && image.naturalWidth > 0))
    .toBe(true);

  // Office files go through the converter; without an office engine the pane reports that state instead of rendering.
  await openThroughQuickOpen(page, 'sample.docx', 'sample.docx');
  // Retained tab panes stay mounted while another tab activates: read only the active pane of sample.docx, and wait for it
  // to finish loading rather than taking a preview or notice from another pane or from a transient load state.
  const officePane = page
    .locator('.editor-tab-pane[data-surface-active="true"]')
    .filter({ has: page.locator('.editor-breadcrumb-current', { hasText: 'sample.docx' }) });
  const officePreview = officePane.locator('.editor-pane-document [data-page="1"] img');
  const officeNotice = officePane.locator('.editor-pane-notice');
  let officeOutcome = '';
  await expect
    .poll(
      async () => {
        if ((await officePreview.count()) > 0) {
          const ready = await officePreview
            .first()
            .evaluate((image: HTMLImageElement) => image.complete && image.naturalWidth > 0)
            .catch(() => false);
          if (ready) {
            officeOutcome = 'preview';
            return officeOutcome;
          }
        }
        if ((await officeNotice.count()) > 0) {
          const text = ((await officeNotice.first().textContent()) ?? '').trim();
          if (text && text !== 'Loading…') {
            officeOutcome = 'notice';
            return officeOutcome;
          }
        }
        return '';
      },
      { timeout: 60_000 }
    )
    .not.toBe('');
  if (officeOutcome === 'preview') {
    await expect(officePreview).toBeVisible();
    await expect(officePreview).toHaveAttribute('alt', 'Preview page 1');
  } else {
    await expect(officeNotice).toContainText(
      /Previewing Office files needs LibreOffice or Microsoft Office|Binary file|File exceeds/
    );
  }
});
