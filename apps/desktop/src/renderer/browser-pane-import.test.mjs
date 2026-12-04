import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';

import React, { act, useState } from 'react';
import { createRoot } from 'react-dom/client';
import { installTestDom } from './test-support/test-dom.mjs';

const { dom } = installTestDom(null, {
  html: '<!doctype html><html><body></body></html>',
  jsdom: {
    url: 'https://easyhub.test/',
  },
  expose: ['HTMLElement', 'KeyboardEvent', 'navigator'],
});
window.requestAnimationFrame = (callback) => window.setTimeout(callback, 0);
window.cancelAnimationFrame = (handle) => window.clearTimeout(handle);
window.HTMLElement.prototype.attachEvent = () => {};
window.HTMLElement.prototype.detachEvent = () => {};

const { BrowserImportDialog } = await import('./BrowserImportDialog.tsx');
const { scheduleBrowserForegroundRepaint, watchBrowserForegroundReturns } = await import(
  './browser-foreground-lifecycle.ts'
);
const {
  browserAutoFitZoom,
  browserViewportZoom,
  browserViewportEmulation,
  readBrowserViewportPreset,
  resolveBrowserViewportPreset,
  writeBrowserViewportPreset,
} = await import('./browser-viewport-mode.ts');

test('Browser viewport presets expose responsive fill and exact device frames', () => {
  assert.deepEqual(resolveBrowserViewportPreset('responsive'), {
    id: 'responsive',
    label: 'Desktop · 100%',
    width: null,
    height: null,
    deviceScaleFactor: 1,
    mobile: false,
    touch: false,
    userAgent: null,
  });
  const iphone = resolveBrowserViewportPreset('phone-390');
  assert.deepEqual(
    {
      id: iphone.id,
      label: iphone.label,
      width: iphone.width,
      height: iphone.height,
    },
    {
      id: 'phone-390',
      label: 'Phone · 390×844',
      width: 390,
      height: 844,
    }
  );
  assert.equal(resolveBrowserViewportPreset('unknown').id, 'responsive');
});

test('Retired device-named viewport ids keep their size class', () => {
  assert.equal(resolveBrowserViewportPreset('iphone-14').id, 'phone-390');
  assert.equal(resolveBrowserViewportPreset('pixel-7').id, 'phone-412');
});

test('Browser viewport emulation carries the preset device metrics', () => {
  const iphone = resolveBrowserViewportPreset('phone-390');
  assert.deepEqual(browserViewportEmulation(iphone), {
    width: 390,
    height: 844,
    deviceScaleFactor: 3,
    mobile: true,
    touch: true,
    userAgent: iphone.userAgent,
  });
  assert.match(iphone.userAgent, /iPhone/);
});

test('Browser viewport zoom follows the preset and pane width', () => {
  const iphone = resolveBrowserViewportPreset('phone-390');
  assert.equal(browserAutoFitZoom(720), 0.5);
  assert.equal(browserAutoFitZoom(1440), 1);
  const normal = resolveBrowserViewportPreset('responsive');
  assert.deepEqual(
    [360, 720, 1440].map((width) => browserViewportZoom(normal, width)),
    [1, 1, 1]
  );
  assert.equal(browserViewportZoom(normal, 720, 1.25), 1.25);
  assert.equal(browserViewportZoom(resolveBrowserViewportPreset('fit'), 720), 0.5);
  assert.equal(browserViewportZoom(iphone, 720), 1);
});

test('Browser viewport choice persists per session and fails closed to responsive', () => {
  window.localStorage.clear();
  assert.equal(readBrowserViewportPreset(window.localStorage, 'alpha').id, 'responsive');

  writeBrowserViewportPreset(window.localStorage, 'alpha', 'phone-412');
  assert.equal(readBrowserViewportPreset(window.localStorage, 'alpha').id, 'phone-412');
  assert.equal(readBrowserViewportPreset(window.localStorage, 'beta').id, 'responsive');

  window.localStorage.setItem('easyhub.browser-viewport.v1:alpha', 'invalid-device');
  assert.equal(readBrowserViewportPreset(window.localStorage, 'alpha').id, 'responsive');
});

test('Browser Use refreshes on visible foreground returns and detaches cleanly', () => {
  const returnWindow = new dom.window.EventTarget();
  const returnDocument = new dom.window.EventTarget();
  let visibilityState = 'visible';
  Object.defineProperty(returnDocument, 'visibilityState', {
    configurable: true,
    get: () => visibilityState,
  });
  let reports = 0;
  const dispose = watchBrowserForegroundReturns(returnWindow, returnDocument, () => {
    reports += 1;
  });

  returnWindow.dispatchEvent(new dom.window.Event('focus'));
  returnWindow.dispatchEvent(new dom.window.Event('pageshow'));
  assert.equal(reports, 2);

  visibilityState = 'hidden';
  returnDocument.dispatchEvent(new dom.window.Event('visibilitychange'));
  assert.equal(reports, 2);

  visibilityState = 'visible';
  returnDocument.dispatchEvent(new dom.window.Event('visibilitychange'));
  assert.equal(reports, 3);

  dispose();
  returnWindow.dispatchEvent(new dom.window.Event('focus'));
  assert.equal(reports, 3);
});

test('Browser Use repaints after the foreground dock layout settles', () => {
  let nextFrame = 0;
  const frames = new Map();
  const frameWindow = {
    requestAnimationFrame(callback) {
      nextFrame += 1;
      frames.set(nextFrame, callback);
      return nextFrame;
    },
    cancelAnimationFrame(frame) {
      frames.delete(frame);
    },
  };
  let reports = 0;
  const dispose = scheduleBrowserForegroundRepaint(frameWindow, () => {
    reports += 1;
  });

  const layoutFrame = frames.get(1);
  frames.delete(1);
  layoutFrame(0);
  assert.equal(reports, 0);
  const paintFrame = frames.get(2);
  frames.delete(2);
  paintFrame(0);
  assert.equal(reports, 1);
  dispose();
  assert.equal(frames.size, 0);
});

function chromeSource({ passwords = true, history = true } = {}) {
  return {
    id: 'chrome',
    name: 'Google Chrome',
    profiles: [{ id: 'Default', name: '길동', accountEmail: 'owner@example.test' }],
    supports: { passwords, history },
    ...(passwords ? {} : { supportReasons: { passwords: 'credential-encryption-unavailable' } }),
  };
}

function renderDialog(api, props = {}) {
  const host = document.createElement('main');
  document.body.append(host);
  const root = createRoot(host);
  window.easyhubDesktop = api;
  return {
    host,
    root,
    render: (open = true, onClose = () => {}) =>
      act(async () => {
        root.render(React.createElement(BrowserImportDialog, { open, onClose, ...props }));
      }),
  };
}

const noticeHeadlines = (host) =>
  [...host.querySelectorAll('.error-notice-copy > span')].map((node) => node.textContent);

const failedRows = (host) =>
  [...host.querySelectorAll('.browser-import-item')]
    .filter((row) => row.querySelector('.browser-import-state.is-failed'))
    .map((row) => row.querySelector('strong').textContent);

test('over Settings, a failed kind is named with its reason and the kinds that worked are done', async () => {
  const view = renderDialog(
    {
      browserProfileImportSources: async () => [chromeSource()],
      onBrowserProfileImportProgress: () => () => {},
      browserProfileImportStart: async (input) => ({
        jobId: input.jobId,
        counts: { passwords: 0, history: 40 },
        errors: { passwords: "Windows could not unlock Chrome's saved key for this account." },
      }),
    },
    { layer: 'settings' }
  );
  try {
    await view.render();
    assert.ok(view.host.querySelector('.settings-confirm-layer > [role="dialog"][data-settings-nested-dialog]'));
    await act(async () => view.host.querySelector('.browser-import-primary').click());
    assert.deepEqual(failedRows(view.host), ['Saved passwords']);
    assert.equal(view.host.querySelectorAll('.browser-import-state.is-completed').length, 1);
    assert.match(view.host.querySelector('.browser-import-items').textContent, /40 imported/);
    assert.match(view.host.textContent, /Failed to import: Windows could not unlock Chrome's saved key/);
    assert.deepEqual(noticeHeadlines(view.host), [
      "Saved passwords could not be imported: Windows could not unlock Chrome's saved key for this account.",
    ]);
  } finally {
    await act(async () => view.root.unmount());
    view.host.remove();
  }
});

test("a kind this build cannot import says why in the UI's language", async () => {
  const { default: i18n } = await import('./i18n.ts');
  const ko = JSON.parse(readFileSync(new URL('./locales/ko.json', import.meta.url), 'utf8'));
  i18n.addResourceBundle('ko', 'translation', ko);
  await i18n.changeLanguage('ko');
  const view = renderDialog({
    browserProfileImportSources: async () => [chromeSource({ passwords: false })],
    onBrowserProfileImportProgress: () => () => {},
  });
  try {
    await view.render();
    const reasons = [...view.host.querySelectorAll('.browser-import-item.is-disabled small')].map(
      (node) => node.textContent
    );
    assert.deepEqual(reasons, [ko['Saved passwords cannot be encrypted on this device.']]);
  } finally {
    await act(async () => view.root.unmount());
    view.host.remove();
    await i18n.changeLanguage('en');
  }
});

test('a refused import keeps the kinds that reported done and fails the rest with the reason', async () => {
  let progress;
  const view = renderDialog({
    browserProfileImportSources: async () => [chromeSource()],
    onBrowserProfileImportProgress: (listener) => {
      progress = listener;
      return () => {};
    },
    browserProfileImportStart: async (input) => {
      progress({ jobId: input.jobId, item: 'history', state: 'completed', count: 5 });
      throw new Error("Error invoking remote method 'easyhub:browser-profile-import-start': Error: Importer stopped.");
    },
  });
  try {
    await view.render();
    await act(async () => view.host.querySelector('.browser-import-primary').click());
    assert.deepEqual(failedRows(view.host), ['Saved passwords']);
    assert.match(view.host.querySelector('.browser-import-items').textContent, /5 imported/);
    assert.match(view.host.textContent, /Failed to import: Importer stopped\./);
    assert.doesNotMatch(view.host.querySelector('.browser-import-items').textContent, /invoking remote method/);
    assert.deepEqual(noticeHeadlines(view.host), ['Saved passwords could not be imported: Importer stopped.']);
  } finally {
    await act(async () => view.root.unmount());
    view.host.remove();
  }
});

/** A desktop bridge whose guided password import answers from `answers` and records every command. */
function guidedApi(answers, calls, extra = {}) {
  return {
    browserProfileImportSources: async () => [chromeSource()],
    onBrowserProfileImportProgress: () => () => {},
    folderPathForFile: (file) => file.path ?? '',
    browserPasswordImport: async (command) => {
      calls.push(command);
      const answer = answers[command.kind];
      if (answer instanceof Error) throw answer;
      return typeof answer === 'function' ? answer(command) : (answer ?? {});
    },
    ...extra,
  };
}

const buttonLabelled = (label) =>
  [...document.querySelectorAll('button')].find((node) => node.textContent.trim() === label);
const noteTexts = () => [...document.querySelectorAll('p[role="note"]')].map((node) => node.textContent);
const dismiss = async (view) => {
  await act(async () => view.root.unmount());
  view.host.remove();
};

test('the primary button is the consent: no approval box, only the selected data is sent, and locked passwords start the guided step', async () => {
  let request;
  const calls = [];
  const view = renderDialog(
    guidedApi({ 'guide-start': { syncedFolder: false } }, calls, {
      browserProfileImportStart: async (input) => {
        request = input;
        return {
          jobId: input.jobId,
          counts: { passwords: 3, history: 0 },
          errors: {},
          passwordReport: { skippedV20: 1204, failed: 2, unchanged: 5, conflicts: 0, canUndo: true },
        };
      },
    })
  );
  try {
    await view.render();
    assert.equal(document.querySelector('.browser-import-admin'), null, 'no approval box');
    const toggles = [...document.querySelectorAll('.browser-import-item input[type="checkbox"]')];
    assert.equal(
      document.querySelector('.browser-import-primary').textContent,
      'Import',
      'passwords and history: a general label'
    );
    await act(async () => toggles[1].click());
    const importButton = document.querySelector('.browser-import-primary');
    assert.equal(importButton.textContent, 'Import Chrome passwords', 'passwords alone');
    assert.equal(importButton.disabled, false);
    await act(async () => importButton.click());

    assert.deepEqual(request.items, ['passwords']);
    assert.equal(request.administratorApproved, true);
    assert.match(document.querySelector('[role="dialog"]').textContent, /Browser data imported/);
    assert.deepEqual(noteTexts(), [
      '3 imported, 1,204 need one more step',
      '5 already saved',
      'Passwords that could not be read: 2',
    ]);
    assert.deepEqual(
      calls.map((call) => call.kind),
      ['close', 'guide-start']
    );
    assert.ok(buttonLabelled('Open Chrome export'), 'the export step is offered');
    assert.ok(buttonLabelled('Undo this import'));
    assert.equal(document.querySelectorAll('.browser-import-state.is-failed').length, 0);
  } finally {
    await dismiss(view);
  }
});

test('a profile with no locked passwords shows no guided step', async () => {
  const calls = [];
  const view = renderDialog(
    guidedApi({}, calls, {
      browserProfileImportStart: async (input) => ({
        jobId: input.jobId,
        counts: { passwords: 0, history: 12 },
        errors: {},
        passwordReport: { skippedV20: 0, failed: 0, unchanged: 0, conflicts: 0, canUndo: false },
      }),
    })
  );
  try {
    await view.render();
    await act(async () => document.querySelector('.browser-import-primary').click());
    assert.equal(document.querySelectorAll('p[role="note"]').length, 0);
    assert.equal(buttonLabelled('Open Chrome export'), undefined);
    assert.deepEqual(
      calls.map((call) => call.kind),
      ['close']
    );
  } finally {
    await dismiss(view);
  }
});

test('with no Chrome profile to read, the same button opens the guided step; Chrome opens, a failed launch shows the address to copy', async () => {
  const calls = [];
  const copied = [];
  window.navigator.clipboard = { writeText: async (text) => copied.push(text) };
  const view = renderDialog(
    guidedApi(
      {
        'guide-start': { syncedFolder: true },
        'guide-status': { state: 'waiting' },
        'open-chrome': { opened: false, address: 'chrome://password-manager/settings' },
      },
      calls,
      { browserProfileImportSources: async () => [] }
    )
  );
  try {
    await view.render();
    assert.equal(document.querySelector('.browser-import-source'), null, 'no profile list');
    assert.equal(
      document.querySelector('#browser-import-description').textContent,
      'Export your passwords from Chrome to bring them in'
    );
    assert.equal(document.querySelector('.error-notice-copy'), null, 'a missing profile is not an error');
    await act(async () => document.querySelector('.browser-import-primary').click());
    assert.equal(document.querySelector('.browser-import-primary'), null, 'the guided step replaces the start button');
    assert.match(document.querySelector('.browser-import-guide').textContent, /Waiting for the exported file/);
    assert.match(document.querySelector('.browser-import-guide').textContent, /syncs to the cloud/);
    await act(async () => buttonLabelled('Open Chrome export').click());
    assert.match(
      document.querySelector('.browser-import-address').textContent,
      /chrome:\/\/password-manager\/settings/
    );
    await act(async () => buttonLabelled('Copy').click());
    assert.deepEqual(copied, ['chrome://password-manager/settings']);
    assert.equal(buttonLabelled('Copied') !== undefined, true);
  } finally {
    await dismiss(view);
    delete window.navigator.clipboard;
  }
});

test('a picked file asks "Import <name>?", imports on confirmation with delete-after on by default, then settles changed passwords and can undo', async () => {
  const calls = [];
  const view = renderDialog(
    guidedApi(
      {
        'guide-start': { syncedFolder: false },
        'pick-file': { file: { token: 'a'.repeat(32), name: '비밀번호.csv' } },
        'import-file': {
          format: 'bitwarden',
          added: 41,
          unchanged: 3,
          conflicts: 2,
          malformed: 2,
          deletion: 'deleted',
          canUndo: true,
        },
        'resolve-conflicts': { overwritten: 2, canUndo: true },
        undo: { removed: 41, restored: 2 },
      },
      calls,
      { browserProfileImportSources: async () => [] }
    )
  );
  try {
    await view.render();
    await act(async () => document.querySelector('.browser-import-primary').click());
    await act(async () => buttonLabelled('Choose file').click());
    assert.match(document.querySelector('.browser-import-confirm').textContent, /Import 비밀번호\.csv\?/);
    assert.equal(
      document.querySelector('.browser-import-check input'),
      null,
      'the delete choice was made before the file was offered'
    );

    await act(async () => buttonLabelled('Import').click());
    assert.deepEqual(calls.at(-1), { kind: 'import-file', token: 'a'.repeat(32), deleteAfter: true });
    assert.deepEqual(noteTexts(), [
      '41 imported from a Bitwarden file · 3 already saved · Rows skipped: 2',
      'The CSV file was deleted.',
    ]);
    assert.match(document.querySelector('.browser-import-conflicts').textContent, /Overwrite 2 changed passwords\?/);
    assert.equal(buttonLabelled('Undo this import'), undefined, 'undo waits until the question is answered');

    await act(async () => buttonLabelled('Overwrite').click());
    assert.deepEqual(calls.at(-1), { kind: 'resolve-conflicts', overwrite: true });
    assert.equal(document.querySelector('.browser-import-conflicts'), null);
    assert.ok(noteTexts().includes('2 overwritten'));

    await act(async () => buttonLabelled('Undo this import').click());
    assert.deepEqual(calls.at(-1), { kind: 'undo' });
    assert.ok(noteTexts().includes('Import undone: 41 removed, 2 restored'));
    assert.equal(buttonLabelled('Undo this import'), undefined);
  } finally {
    await dismiss(view);
  }
});

test('the delete-after choice is sent as set, and skipping the changed passwords overwrites nothing', async () => {
  const calls = [];
  const view = renderDialog(
    guidedApi(
      {
        'guide-start': { syncedFolder: false },
        'pick-file': { file: { token: 'b'.repeat(32), name: 'export.csv' } },
        'import-file': {
          format: 'chrome',
          added: 0,
          unchanged: 0,
          conflicts: 1,
          malformed: 0,
          deletion: 'not-requested',
          canUndo: false,
        },
        'resolve-conflicts': { overwritten: 0, canUndo: false },
      },
      calls,
      { browserProfileImportSources: async () => [] }
    )
  );
  try {
    await view.render();
    await act(async () => document.querySelector('.browser-import-primary').click());
    const check = document.querySelector('.browser-import-check input');
    assert.equal(check.checked, true, 'recommended, so on by default');
    await act(async () => check.click());
    await act(async () => buttonLabelled('Choose file').click());
    await act(async () => buttonLabelled('Import').click());
    assert.deepEqual(calls.at(-1), { kind: 'import-file', token: 'b'.repeat(32), deleteAfter: false });
    assert.ok(noteTexts().some((text) => /Delete the CSV file now/.test(text)));
    assert.match(document.querySelector('.browser-import-conflicts').textContent, /Overwrite 1 changed password\?/);
    await act(async () => buttonLabelled('Skip').click());
    assert.deepEqual(calls.at(-1), { kind: 'resolve-conflicts', overwrite: false });
    assert.equal(
      noteTexts().some((text) => /overwritten/.test(text)),
      false
    );
  } finally {
    await dismiss(view);
  }
});

test('a file the watcher finds is offered once polling sees it, and declining it keeps the guide waiting', async () => {
  const calls = [];
  const found = { state: 'found', candidate: { token: 'c'.repeat(32), name: 'Chrome Passwords.csv' } };
  const view = renderDialog(
    guidedApi({ 'guide-start': { syncedFolder: false }, 'guide-status': found }, calls, {
      browserProfileImportSources: async () => [],
    })
  );
  try {
    await view.render();
    await act(async () => document.querySelector('.browser-import-primary').click());
    await act(async () => new Promise((resolve) => setTimeout(resolve, 1_700)));
    assert.match(document.querySelector('.browser-import-confirm').textContent, /Import Chrome Passwords\.csv\?/);
    await act(async () => buttonLabelled('Not this file').click());
    assert.equal(document.querySelector('.browser-import-confirm'), null);
    await act(async () => new Promise((resolve) => setTimeout(resolve, 1_700)));
    assert.equal(document.querySelector('.browser-import-confirm'), null, 'a file turned down is not offered again');
    assert.ok(calls.filter((call) => call.kind === 'guide-status').length >= 2);
  } finally {
    await dismiss(view);
  }
});

test('an expired watch says so and can start again', async () => {
  const calls = [];
  const view = renderDialog(
    guidedApi({ 'guide-start': { syncedFolder: false }, 'guide-status': { state: 'expired' } }, calls, {
      browserProfileImportSources: async () => [],
    })
  );
  try {
    await view.render();
    await act(async () => document.querySelector('.browser-import-primary').click());
    await act(async () => new Promise((resolve) => setTimeout(resolve, 1_700)));
    assert.match(document.querySelector('.browser-import-guide').textContent, /No exported file appeared/);
    await act(async () => buttonLabelled('Try again').click());
    assert.equal(calls.filter((call) => call.kind === 'guide-start').length, 2);
  } finally {
    await dismiss(view);
  }
});

test('a dropped file goes to main by its native path, and a file with no native path is ignored', async () => {
  const calls = [];
  const view = renderDialog(
    guidedApi(
      {
        'guide-start': { syncedFolder: false },
        'use-dropped-file': { file: { token: 'd'.repeat(32), name: 'dropped.csv' } },
      },
      calls,
      { browserProfileImportSources: async () => [] }
    )
  );
  try {
    await view.render();
    await act(async () => document.querySelector('.browser-import-primary').click());
    const zone = document.querySelector('.browser-import-drop');
    const drop = (files) => {
      const event = new window.Event('drop', { bubbles: true, cancelable: true });
      event.dataTransfer = { files };
      return act(async () => zone.dispatchEvent(event));
    };
    await drop([{ path: '' }]);
    assert.equal(
      calls.some((call) => call.kind === 'use-dropped-file'),
      false
    );
    await drop([{ path: '/home/me/Downloads/dropped.csv' }]);
    assert.deepEqual(calls.at(-1), { kind: 'use-dropped-file', path: '/home/me/Downloads/dropped.csv' });
    assert.match(document.querySelector('.browser-import-confirm').textContent, /Import dropped\.csv\?/);
  } finally {
    await dismiss(view);
  }
});

test('a file that cannot be imported says why and the dialog stays usable', async () => {
  const calls = [];
  const view = renderDialog(
    guidedApi(
      {
        'guide-start': { syncedFolder: false },
        'pick-file': { file: { token: 'e'.repeat(32), name: 'bad.csv' } },
        'import-file': new Error(
          "Error invoking remote method 'easyhub:browser-password-import': Error: The file ends inside a quoted field."
        ),
      },
      calls,
      { browserProfileImportSources: async () => [] }
    )
  );
  try {
    await view.render();
    await act(async () => document.querySelector('.browser-import-primary').click());
    await act(async () => buttonLabelled('Choose file').click());
    await act(async () => buttonLabelled('Import').click());
    assert.match(view.host.textContent, /Couldn't import the password file\./);
    assert.doesNotMatch(view.host.textContent, /invoking remote method/);
    assert.equal(buttonLabelled('Choose file').disabled, false, 'back at the guided step');
  } finally {
    await dismiss(view);
  }
});

test('closing the dialog tells main to stop watching and forget what could be undone', async () => {
  const calls = [];
  const view = renderDialog(guidedApi({}, calls));
  await view.render();
  await dismiss(view);
  assert.deepEqual(
    calls.map((call) => call.kind),
    ['close', 'close']
  );
});

test('a paired remote client has no guided step', async () => {
  const view = renderDialog({
    browserProfileImportSources: async () => [chromeSource()],
    onBrowserProfileImportProgress: () => () => {},
  });
  try {
    await view.render();
    assert.equal(buttonLabelled('Open Chrome export'), undefined);
    assert.equal(document.querySelector('.browser-import-guide'), null);
  } finally {
    await dismiss(view);
  }
});

test('import dialog starts only one job when submit is activated twice', async () => {
  let starts = 0;
  let finish;
  const view = renderDialog({
    browserProfileImportSources: async () => [chromeSource({ passwords: false })],
    onBrowserProfileImportProgress: () => () => {},
    browserProfileImportStart: async (input) => {
      starts += 1;
      return await new Promise((resolve) => {
        finish = () =>
          resolve({
            jobId: input.jobId,
            counts: { passwords: 0, history: 1 },
            errors: {},
          });
      });
    },
  });

  try {
    await view.render();
    const importButton = document.querySelector('.browser-import-primary');
    assert.ok(importButton);
    await act(async () => {
      importButton.click();
      importButton.click();
    });
    assert.equal(starts, 1);
    await act(async () => finish());
  } finally {
    await act(async () => view.root.unmount());
    view.host.remove();
  }
});

test('import dialog closes with Escape and restores the trigger focus', async () => {
  window.easyhubDesktop = {
    browserProfileImportSources: async () => [chromeSource()],
    onBrowserProfileImportProgress: () => () => {},
  };
  const host = document.createElement('main');
  document.body.append(host);
  const root = createRoot(host);

  function Harness() {
    const [open, setOpen] = useState(false);
    return React.createElement(
      React.Fragment,
      null,
      React.createElement(
        'button',
        {
          id: 'import-trigger',
          type: 'button',
          onClick: () => setOpen(true),
        },
        '열기'
      ),
      React.createElement(BrowserImportDialog, {
        open,
        onClose: () => setOpen(false),
      })
    );
  }

  try {
    await act(async () => root.render(React.createElement(Harness)));
    const trigger = document.querySelector('#import-trigger');
    trigger.focus();
    await act(async () => trigger.click());
    assert.ok(document.querySelector('[role="dialog"]'));
    assert.match(document.querySelector('[role="dialog"]').textContent, /Import from browser/);

    await act(async () => {
      document.dispatchEvent(
        new window.KeyboardEvent('keydown', {
          key: 'Escape',
          bubbles: true,
          cancelable: true,
        })
      );
    });
    assert.equal(document.querySelector('[role="dialog"]'), null);
    assert.equal(document.activeElement, trigger);
  } finally {
    await act(async () => root.unmount());
    host.remove();
  }
});

test('a paired client sees saved passwords as available on the PC only, and history stays importable', async () => {
  const view = renderDialog({
    browserProfileImportSources: async () => [
      {
        id: 'chrome',
        name: 'Google Chrome',
        profiles: [{ id: 'Default', name: 'Person 1' }],
        supports: { passwords: false, history: true },
        supportReasons: { passwords: 'local-only' },
      },
    ],
    onBrowserProfileImportProgress: () => () => {},
  });
  try {
    await view.render();
    const reasons = [...document.querySelectorAll('.browser-import-item.is-disabled small')].map(
      (node) => node.textContent
    );
    assert.deepEqual(reasons, ['Saved passwords can be imported only on the PC itself.']);
    const boxes = [...document.querySelectorAll('.browser-import-item input[type="checkbox"]')];
    assert.deepEqual(
      boxes.map((box) => [box.checked, box.disabled]),
      [
        [false, true],
        [true, false],
      ]
    );
    assert.equal(document.querySelector('.browser-import-admin'), null, 'nothing to approve for history alone');
    assert.equal(document.querySelector('.browser-import-primary').disabled, false);
  } finally {
    await act(async () => view.root.unmount());
    view.host.remove();
  }
});
