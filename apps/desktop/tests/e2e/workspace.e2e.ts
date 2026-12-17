// Group `workspace`: editor, terminal, git, GitHub status and Office/PDF in one project folder. The folder is the git
// fixture of fixtures.mjs (`hello.md` and `notes.txt` committed on main); the rows share it and run in this order:
// E1 edits and saves hello.md, so G1 finds exactly that one change to review and commit.
//
// Migrated and verified: E1. Scaffolded (test.fixme, pattern in the comment): T1, G1, GH1, O1.

import { readFile } from 'node:fs/promises';

import { HELLO_AFTER, HELLO_BEFORE } from '../../scripts/e2e/fixtures.mjs';
import { expect, test } from './fixtures/app';
import { stubOpenDialog } from './helpers/dialogs';
import { openRailView } from './helpers/shell';

test.describe.configure({ mode: 'serial' });

/** The slice of the preload bridge this group reads; the renderer's own types are not part of the test project. */
interface DesktopBridge {
  easyhubDesktop: { listProjects(): Promise<{ path: string }[]> };
}

/** The file as the app wrote it, line endings normalised: the editor keeps the platform's own. */
async function readLf(path: string): Promise<string> {
  return (await readFile(path, 'utf8')).replace(/\r\n/g, '\n');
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

test.fixme('[T1] Open a terminal and run a command', async () => {
  // pattern: command palette 'Create New Terminal'; expect '.xterm-helper-textarea' attached; focus it and
  //   page.keyboard.insertText('echo EASYHUB_E2E_TERMINAL_OK'); press Enter; poll the text of '.xterm-accessibility-tree'
  //   (or '.xterm-rows') until it contains the marker twice (the echoed input line and the output line).
  //   The shell is the platform's (PowerShell or ComSpec on Windows, the login shell elsewhere); `echo` prints the marker in all.
  // stubs: none. fixtures: workspace-git (the terminal opens in the project folder; assert its cwd with `pwd`/`cd` output if needed).
});

test.fixme('[G1] Review a change in source control and commit it', async () => {
  // pattern: needs the change E1 left in hello.md. openRailView('source-control'); wait for
  //   'button[aria-label="Open changes hello.md"]'; click it and expect the diff view; fill '.dock-scm-commit-summary'
  //   with 'Update hello from functional test'; click '.dock-scm-commit-button'; poll workspace.subjects()[0] until it
  //   equals the summary, and expect workspace.statusLines() to be empty (the git CLI of the fixture, not the UI, is the evidence).
  // stubs: none. fixtures: workspace-git.
});

test.fixme('[GH1] GitHub integration reports its sign-in state', async () => {
  // pattern: openRailView('extensions'); click button[aria-label="Git & GitHub"]; read the dialog text and
  //   window.easyhubDesktop.githubCliStatus(); both must agree with the `gh auth status` the stub below answers. Never sign in.
  // stubs: a `gh` script first on PATH (set in the launch env) that prints a fixed signed-out status and exits 1, plus a
  //   signed-in variant for a second assertion; the real `gh` of the machine and its credentials must never be reached.
  // fixtures: none.
});

test.fixme('[O1] Open a PDF and an Office file', async () => {
  // pattern: createCannedFiles(<profile>/office) from fixtures.mjs, placed inside the project folder; quick open
  //   'sample.pdf'; expect the PDF viewer surface in the renderer. 'sample.docx' goes through the Office viewer, which is an
  //   os-surface check (LibreOffice or another program's window): assert only that the open request is accepted and the
  //   viewer reports its state; the rendering itself stays on the manual checklist.
  // stubs: dialog.showOpenDialog (helpers/dialogs.ts) when a row opens the file through the picker. fixtures: canned-pdf, canned-docx.
});
