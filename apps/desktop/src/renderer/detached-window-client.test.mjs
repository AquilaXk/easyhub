import assert from 'node:assert/strict';
import test from 'node:test';
import { installTestDom } from './test-support/test-dom.mjs';
import {
  buildDetachedWindowUrl,
  detachSurfaceToWindow,
  handleDetachedWindowClosed,
  isDetachedTarget,
  isDragOutsideWindow,
  listDetachedWindows,
  redockSurfaceFromWindow,
  syncPreferenceAcrossWindows,
  takePreservedDetachedDraft,
} from './detached-window-client.ts';
import { getSingleTabMode, setSingleTabMode } from './single-tab-preference.ts';
import { getFileLinkOpenMode, requiresExternalFileLinkPrompt, setFileLinkOpenMode } from './file-link-preference.ts';

test('separate window mode detaches, redocks, preserves drafts, ends terminal on close, and syncs prefs', (t) => {
  const { window } = installTestDom(t, { rootId: 'root' });
  const openedUrls = [];
  const endedTerminals = [];
  const broadcasts = [];

  const url = buildDetachedWindowUrl('http://localhost:5173/', {
    kind: 'conversation',
    targetId: 'sess-42',
    title: 'Fix auth',
    sidePanelView: 'changes',
  });
  assert.match(url, /detached=1/);
  assert.match(url, /surface=conversation/);
  assert.match(url, /target=sess-42/);
  assert.match(url, /sidePanel=changes/);

  assert.equal(isDragOutsideWindow({ clientX: -30, clientY: 100 }, { width: 1000, height: 800 }), true);
  assert.equal(isDragOutsideWindow({ clientX: 500, clientY: 400 }, { width: 1000, height: 800 }), false);

  const conv = detachSurfaceToWindow(
    { kind: 'conversation', targetId: 'sess-42', title: 'Fix auth', sidePanelView: 'files' },
    (nextUrl) => {
      openedUrls.push(nextUrl);
      return true;
    }
  );
  assert.equal(openedUrls.length, 1);
  assert.equal(isDetachedTarget('conversation', 'sess-42'), true);

  // Closing detached conversation preserves unsent draft.
  handleDetachedWindowClosed(conv.windowId, {
    draftText: 'unsent follow-up',
    broadcast: (msg) => broadcasts.push(msg),
  });
  assert.equal(isDetachedTarget('conversation', 'sess-42'), false);
  assert.equal(takePreservedDetachedDraft('sess-42'), 'unsent follow-up');
  assert.equal(takePreservedDetachedDraft('sess-42'), null);

  // Detached terminal close triggers terminal termination callback.
  const term = detachSurfaceToWindow(
    { kind: 'terminal', targetId: 'term-9', terminalId: 'pty-9', title: 'zsh' },
    () => true
  );
  handleDetachedWindowClosed(term.windowId, {
    onEndTerminal: (id) => endedTerminals.push(id),
    broadcast: (msg) => broadcasts.push(msg),
  });
  assert.deepEqual(endedTerminals, ['pty-9']);
  assert.ok(broadcasts.some((msg) => msg.type === 'terminal-closed' && msg.terminalId === 'pty-9'));

  // Redock broadcasts dock-back and removes descriptor.
  detachSurfaceToWindow({ kind: 'studio', targetId: 'board-1', title: 'Studio' }, () => true);
  redockSurfaceFromWindow('studio', 'board-1', 'Studio', (msg) => broadcasts.push(msg));
  assert.equal(listDetachedWindows().length, 0);
  assert.ok(broadcasts.some((msg) => msg.type === 'dock-back' && msg.payload.kind === 'studio'));

  // Cross-window preference sync writes localStorage.
  syncPreferenceAcrossWindows('easyhub.desktop.test-pref', 'dark');
  assert.equal(window.localStorage.getItem('easyhub.desktop.test-pref'), 'dark');
});

test('single-tab defaults to false and file-link open preference always prompts on risky files', (t) => {
  installTestDom(t, { rootId: 'root' });
  assert.equal(getSingleTabMode(), false);
  setSingleTabMode(true);
  assert.equal(getSingleTabMode(), true);
  setSingleTabMode(false);

  assert.equal(getFileLinkOpenMode(), 'in-app');
  setFileLinkOpenMode('os-default');
  assert.equal(getFileLinkOpenMode(), 'os-default');

  assert.equal(requiresExternalFileLinkPrompt('/tmp/report.xlsm'), true);
  assert.equal(requiresExternalFileLinkPrompt('/tmp/install.sh'), true);
  assert.equal(requiresExternalFileLinkPrompt('\\\\fileserver\\share\\doc.pdf'), true);
  assert.equal(requiresExternalFileLinkPrompt('smb://nas/share/notes.txt'), true);
  assert.equal(requiresExternalFileLinkPrompt('/tmp/readme.md'), false);
});
