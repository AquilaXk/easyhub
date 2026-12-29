import assert from 'node:assert/strict';
import { EventEmitter } from 'node:events';
import test from 'node:test';

import {
  broadcastPreferenceSync,
  DETACHED_PREFERENCE_SYNC_CHANNEL,
  DETACHED_WINDOW_KINDS,
  DetachedWindowManager,
  isDetachedWindowKind,
  resolveDetachedWindowBounds,
} from './detached-windows.ts';

function fakeWindow(id) {
  const emitter = new EventEmitter();
  let destroyed = false;
  let focused = 0;
  let shown = 0;
  let closed = 0;
  const sent = [];
  const win = {
    id,
    get focusedCount() {
      return focused;
    },
    get shownCount() {
      return shown;
    },
    get closeCount() {
      return closed;
    },
    sent,
    isDestroyed: () => destroyed,
    isMinimized: () => false,
    restore: () => {},
    show: () => {
      shown += 1;
    },
    focus: () => {
      focused += 1;
    },
    close: () => {
      closed += 1;
      if (!destroyed) {
        destroyed = true;
        emitter.emit('closed');
      }
    },
    emitClosed: () => {
      destroyed = true;
      emitter.emit('closed');
    },
    once: (event, listener) => emitter.once(event, listener),
    webContents: {
      isDestroyed: () => destroyed,
      send: (channel, payload) => sent.push({ channel, payload }),
    },
  };
  return win;
}

const multiMonitorScreen = {
  getPrimaryDisplay: () => ({ workArea: { x: 0, y: 0, width: 1440, height: 900 } }),
  getDisplayMatching: (rect) =>
    rect.x >= 1440
      ? { workArea: { x: 1440, y: 0, width: 1920, height: 1080 } }
      : { workArea: { x: 0, y: 0, width: 1440, height: 900 } },
};

test('isDetachedWindowKind recognizes all 6 supported detached window kinds', () => {
  assert.deepEqual(
    [...DETACHED_WINDOW_KINDS],
    ['conversation', 'terminal', 'browser', 'visualize', 'studio', 'settings']
  );
  for (const kind of DETACHED_WINDOW_KINDS) {
    assert.equal(isDetachedWindowKind(kind), true);
  }
  assert.equal(isDetachedWindowKind('unknown'), false);
});

test('resolveDetachedWindowBounds clamps safely to the matching monitor workArea', () => {
  // Off-screen to the right of secondary monitor -> clamped cleanly inside secondary monitor workArea
  const secondary = resolveDetachedWindowBounds(
    'terminal',
    { x: 5000, y: 2000, width: 900, height: 600 },
    multiMonitorScreen
  );
  assert.equal(secondary.x, 1440 + 1920 - 900);
  assert.equal(secondary.y, 1080 - 600);
  assert.equal(secondary.width, 900);
  assert.equal(secondary.height, 600);

  // Oversized window on primary monitor -> shrunk to workArea size
  const oversized = resolveDetachedWindowBounds(
    'conversation',
    { x: -300, y: -100, width: 3000, height: 2000 },
    multiMonitorScreen
  );
  assert.equal(oversized.x, 0);
  assert.equal(oversized.y, 0);
  assert.equal(oversized.width, 1440);
  assert.equal(oversized.height, 900);
});

test('DetachedWindowManager deduplicates open targets, invokes terminal-end on close, and preserves drafts on close/archive', () => {
  let nextId = 10;
  const created = [];
  const endedTerminals = [];
  const preservedDrafts = [];
  const dockedBack = [];

  const manager = new DetachedWindowManager({
    screen: multiMonitorScreen,
    createWindow: (spec, bounds) => {
      const win = fakeWindow(nextId++);
      created.push({ spec, bounds, win });
      return win;
    },
    onTerminalWindowClosed: (terminalId, windowId) => {
      endedTerminals.push({ terminalId, windowId });
    },
    onDraftPreserve: (context) => {
      preservedDrafts.push(context);
    },
    onDockBack: (record) => {
      dockedBack.push(record.key);
    },
  });

  // Open conversation with side panels
  const conv = manager.open({
    kind: 'conversation',
    targetId: 'sess-1',
    sidePanels: ['files', 'changes'],
  });
  assert.deepEqual(conv.sidePanels, ['files', 'changes']);
  assert.equal(manager.size, 1);

  // Opening the same conversation again focuses existing window instead of duplicating
  const convAgain = manager.open({ kind: 'conversation', targetId: 'sess-1' });
  assert.equal(convAgain.windowId, conv.windowId);
  assert.equal(created.length, 1);
  assert.equal(created[0].win.focusedCount, 1);

  // Open detached terminal and close it -> invokes terminal-end callback once
  const term = manager.open({ kind: 'terminal', targetId: 'term-1', terminalId: 'pty-42' });
  assert.equal(manager.size, 2);
  created[1].win.emitClosed();
  assert.deepEqual(endedTerminals, [{ terminalId: 'pty-42', windowId: term.windowId }]);
  assert.equal(manager.size, 1);

  // Archive detached conversation -> preserves draft with reason 'archive' and closes window once
  assert.equal(manager.archive('conversation', 'sess-1'), true);
  assert.deepEqual(preservedDrafts, [
    {
      windowId: conv.windowId,
      kind: 'conversation',
      targetId: 'sess-1',
      sessionId: 'sess-1',
      reason: 'archive',
    },
  ]);
  assert.equal(manager.size, 0);

  // Dock back a terminal window -> invokes onDockBack WITHOUT ending the terminal
  const dockTerm = manager.open({ kind: 'terminal', targetId: 'term-2', terminalId: 'pty-99' });
  assert.equal(manager.dockBack('terminal', 'term-2'), true);
  assert.deepEqual(dockedBack, ['terminal:term-2']);
  assert.equal(endedTerminals.length, 1, 'docking a terminal back must not terminate it');
  assert.equal(manager.getByWindowId(dockTerm.windowId), undefined);
});

test('broadcastPreferenceSync and manager.syncPreferences deliver patches to all live windows excluding sender', () => {
  const mainWin = fakeWindow(1);
  const destroyedWin = fakeWindow(2);
  destroyedWin.emitClosed();
  let nextId = 3;

  const manager = new DetachedWindowManager({
    screen: multiMonitorScreen,
    getAllWindows: () => [mainWin, destroyedWin],
    createWindow: () => fakeWindow(nextId++),
  });

  const settingsWin = manager.open({ kind: 'settings', targetId: 'main' });
  const vizWin = manager.open({ kind: 'visualize', targetId: 'viz-1' });

  const delivered = manager.syncPreferences({ theme: 'tokyo-night' }, settingsWin.windowId);
  assert.equal(delivered, 2, 'should reach main window and visualize window, skipping sender & destroyed');
  assert.deepEqual(mainWin.sent, [{ channel: DETACHED_PREFERENCE_SYNC_CHANNEL, payload: { theme: 'tokyo-night' } }]);
  assert.deepEqual(vizWin.window.sent, [
    { channel: DETACHED_PREFERENCE_SYNC_CHANNEL, payload: { theme: 'tokyo-night' } },
  ]);
  assert.deepEqual(settingsWin.window.sent, []);

  // Direct helper test
  const directDelivered = broadcastPreferenceSync([mainWin, destroyedWin], { fontSize: 14 });
  assert.equal(directDelivered, 1);

  manager.disposeAll();
  assert.equal(manager.size, 0);
});
