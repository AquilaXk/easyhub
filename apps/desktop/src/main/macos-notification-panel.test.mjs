import assert from 'node:assert/strict';
import { EventEmitter } from 'node:events';
import { test } from 'node:test';
import {
  MACOS_NOTIFICATION_MAX_CARDS,
  MACOS_NOTIFICATION_PANEL_HEIGHT,
  MACOS_NOTIFICATION_PANEL_IPC,
  MACOS_NOTIFICATION_PANEL_MARGIN,
  MACOS_NOTIFICATION_PANEL_WIDTH,
} from '../shared/macos-notification-panel.ts';
import { NOTIFICATION_BODY_CHARS, NOTIFICATION_TITLE_CHARS } from './connections/server-notifier.ts';
import {
  buildMacNotificationPanelHtml,
  createMacNotificationPanelManager,
  escapeNotificationHtml,
  macNotificationPanelBounds,
  sanitizeNotificationContent,
} from './macos-notification-panel.ts';

function createFakeWindow(bounds) {
  const ipc = new EventEmitter();
  const winEvents = new EventEmitter();
  let destroyed = false;
  let visible = false;
  const sent = [];
  const calls = [];
  const win = {
    bounds,
    sent,
    calls,
    ipc,
    webContents: {
      isDestroyed: () => destroyed,
      send(channel, ...args) {
        sent.push({ channel, args });
      },
      ipc: {
        on: (ch, fn) => ipc.on(ch, fn),
        removeListener: (ch, fn) => ipc.removeListener(ch, fn),
      },
    },
    isDestroyed: () => destroyed,
    isVisible: () => visible,
    destroy() {
      destroyed = true;
      visible = false;
      calls.push(['destroy']);
      winEvents.emit('closed');
    },
    hide() {
      visible = false;
      calls.push(['hide']);
    },
    showInactive() {
      visible = true;
      calls.push(['showInactive']);
    },
    setBounds(next) {
      this.bounds = next;
      calls.push(['setBounds', next]);
    },
    setIgnoreMouseEvents(ignore, options) {
      calls.push(['setIgnoreMouseEvents', ignore, options]);
    },
    setVisibleOnAllWorkspaces(flag, options) {
      calls.push(['setVisibleOnAllWorkspaces', flag, options]);
    },
    setAlwaysOnTop(flag, level) {
      calls.push(['setAlwaysOnTop', flag, level]);
    },
    async loadURL(url) {
      calls.push(['loadURL', url]);
    },
    on(event, fn) {
      winEvents.on(event, fn);
    },
  };
  return win;
}

test('escapeNotificationHtml neutralizes XSS payloads and sanitizeNotificationContent bounds title/body', () => {
  assert.equal(
    escapeNotificationHtml(`<img src=x onerror="alert('xss')">&`),
    '&lt;img src=x onerror=&quot;alert(&#39;xss&#39;)&quot;&gt;&amp;'
  );

  const sanitized = sanitizeNotificationContent({
    title: `Lead\u0000\n${'A'.repeat(200)}`,
    body: `Done\u0007\n${'B'.repeat(400)}`,
  });
  assert.equal([...sanitized.title].length, NOTIFICATION_TITLE_CHARS);
  assert.equal(sanitized.title.includes('\n'), false);
  assert.equal(sanitized.title.includes('\u0000'), false);
  assert.equal([...sanitized.body].length, NOTIFICATION_BODY_CHARS);
  assert.equal(sanitized.body.includes('\u0007'), false);
  assert.equal(sanitized.tone, 'ok');

  const html = buildMacNotificationPanelHtml('light');
  assert.ok(html.includes(`default-src 'none'; style-src 'unsafe-inline'`));
  assert.equal(html.includes('<script'), false);
  assert.ok(html.includes(`width: ${MACOS_NOTIFICATION_PANEL_WIDTH}px`));
  assert.ok(html.includes(`height: ${MACOS_NOTIFICATION_PANEL_HEIGHT}px`));
});

test('macNotificationPanelBounds places fixed 384x320 card at top-right of display work area', () => {
  const bounds = macNotificationPanelBounds({ x: 0, y: 25, width: 1728, height: 1080 });
  assert.deepEqual(bounds, {
    x: 1728 - MACOS_NOTIFICATION_PANEL_WIDTH - MACOS_NOTIFICATION_PANEL_MARGIN,
    y: 25 + MACOS_NOTIFICATION_PANEL_MARGIN,
    width: MACOS_NOTIFICATION_PANEL_WIDTH,
    height: MACOS_NOTIFICATION_PANEL_HEIGHT,
  });
});

test('panel configures macOS workspace/mouse-ignore flags, emits show/click/close, and pauses timer on hover', async () => {
  const windows = [];
  let theme = 'dark';
  let onThemeChange = null;
  const timers = new Map();
  let nextTimerId = 1;

  const manager = createMacNotificationPanelManager({
    createWindow: (bounds) => {
      const win = createFakeWindow(bounds);
      windows.push(win);
      return win;
    },
    getDisplayWorkArea: () => ({ x: 0, y: 25, width: 1440, height: 875 }),
    getTheme: () => theme,
    onThemeChanged: (listener) => {
      onThemeChange = listener;
      return () => {
        onThemeChange = null;
      };
    },
    autoDismissMs: 5_000,
    setTimeout: (fn, ms) => {
      const id = nextTimerId++;
      timers.set(id, { fn, ms });
      return id;
    },
    clearTimeout: (id) => {
      timers.delete(id);
    },
  });

  const events = [];
  const handle = manager.createNotification({ title: 'Lead', body: 'Build succeeded' });
  handle.on('show', () => events.push('show'));
  handle.on('click', () => events.push('click'));
  handle.on('close', () => events.push('close'));

  handle.show();
  assert.equal(windows.length, 1);
  const win = windows[0];
  assert.deepEqual(events, ['show']);
  // First show waits for renderer ready before calling showInactive so no blank frame flashes.
  assert.equal(win.isVisible(), false);
  assert.ok(
    win.calls.some(
      (call) =>
        call[0] === 'setVisibleOnAllWorkspaces' &&
        call[1] === true &&
        call[2]?.visibleOnFullScreen === true &&
        call[2]?.skipTransformProcessType === true
    )
  );
  assert.ok(
    win.calls.some((call) => call[0] === 'setIgnoreMouseEvents' && call[1] === true && call[2]?.forward === true)
  );

  // Renderer ready pushes current state with dark theme and reveals the panel inactively.
  win.ipc.emit(MACOS_NOTIFICATION_PANEL_IPC.ready, {});
  assert.equal(win.isVisible(), true);
  assert.ok(win.calls.some((call) => call[0] === 'showInactive'));
  const stateMsg = win.sent.find((m) => m.channel === MACOS_NOTIFICATION_PANEL_IPC.state);
  assert.equal(stateMsg.args[0].theme, 'dark');
  assert.equal(stateMsg.args[0].cards.length, 1);
  const cardId = stateMsg.args[0].cards[0].id;

  // Theme update pushes light theme to live panel.
  theme = 'light';
  onThemeChange();
  const latestThemeState = win.sent.filter((m) => m.channel === MACOS_NOTIFICATION_PANEL_IPC.state).at(-1);
  assert.equal(latestThemeState.args[0].theme, 'light');

  // Hover disables mouse-ignore and pauses auto-dismiss timer; leave restores both.
  assert.equal(timers.size, 1);
  win.ipc.emit(MACOS_NOTIFICATION_PANEL_IPC.hover, {}, true);
  assert.deepEqual(win.calls.at(-1), ['setIgnoreMouseEvents', false, { forward: true }]);
  assert.equal(timers.size, 0);

  win.ipc.emit(MACOS_NOTIFICATION_PANEL_IPC.hover, {}, false);
  assert.deepEqual(win.calls.at(-1), ['setIgnoreMouseEvents', true, { forward: true }]);
  assert.equal(timers.size, 1);

  // Clicking the card emits 'click' and hides empty panel.
  win.ipc.emit(MACOS_NOTIFICATION_PANEL_IPC.click, {}, cardId);
  assert.deepEqual(events, ['show', 'click']);
  assert.equal(manager.activeCount(), 0);
  assert.equal(win.isVisible(), false);

  // Subsequent notification after panelReady reveals immediately without waiting for another ready IPC.
  const second = manager.createNotification({ title: 'Lead', body: 'Second notice' });
  second.show();
  assert.equal(win.isVisible(), true);
  second.close();
  assert.equal(win.isVisible(), false);

  manager.dispose();
  assert.equal(win.isDestroyed(), true);
});

test('panel caps stacked cards at MAX_CARDS and forwards Web Audio chime payloads with error tone', async () => {
  const windows = [];
  const manager = createMacNotificationPanelManager({
    createWindow: (bounds) => {
      const win = createFakeWindow(bounds);
      windows.push(win);
      return win;
    },
    getDisplayWorkArea: () => ({ x: 0, y: 0, width: 1280, height: 800 }),
    getTheme: () => 'dark',
    autoDismissMs: 0,
  });

  const closed = [];
  for (let i = 0; i < MACOS_NOTIFICATION_MAX_CARDS + 1; i += 1) {
    const h = manager.createNotification({ title: `Task ${i}`, body: i === 3 ? 'Task failed' : 'Done' });
    h.on('close', () => closed.push(i));
    h.show();
  }
  assert.equal(manager.activeCount(), MACOS_NOTIFICATION_MAX_CARDS);
  assert.deepEqual(closed, [0]);
  assert.equal(manager.lastTone(), 'error');

  const win = windows[0];
  win.ipc.emit(MACOS_NOTIFICATION_PANEL_IPC.ready, {});

  assert.equal(await manager.playChime({ volume: 0 }), 'suppressed:volume-muted');
  assert.equal(await manager.playChime({ volume: 80 }), 'played');
  const chimeMsg = win.sent.filter((m) => m.channel === MACOS_NOTIFICATION_PANEL_IPC.chime).at(-1);
  assert.deepEqual(chimeMsg.args[0], { ok: false, volume: 80 });

  // Explicit ok: true (e.g., sound preview) overrides a previous error tone.
  assert.equal(await manager.playChime({ ok: true, volume: 75 }), 'played');
  const previewChimeMsg = win.sent.filter((m) => m.channel === MACOS_NOTIFICATION_PANEL_IPC.chime).at(-1);
  assert.deepEqual(previewChimeMsg.args[0], { ok: true, volume: 75 });

  manager.dispose();
});
