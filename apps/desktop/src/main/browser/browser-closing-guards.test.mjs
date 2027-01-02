import assert from 'node:assert/strict';
import { EventEmitter } from 'node:events';
import { registerHooks } from 'node:module';
import test from 'node:test';

class FakeContentView {
  constructor() {
    this.children = [];
  }
  addChildView(view) {
    if (!this.children.includes(view)) this.children.push(view);
  }
  removeChildView(view) {
    const idx = this.children.indexOf(view);
    if (idx >= 0) this.children.splice(idx, 1);
  }
}

class FakeBaseWindow extends EventEmitter {
  constructor() {
    super();
    this.destroyed = false;
    this.visible = true;
    this.bounds = { x: 0, y: 0, width: 1024, height: 768 };
    this.contentView = new FakeContentView();
  }
  isDestroyed() {
    return this.destroyed;
  }
  isVisible() {
    return this.visible;
  }
  isMinimized() {
    return false;
  }
  showInactive() {
    this.visible = true;
  }
  getContentSize() {
    return [this.bounds.width, this.bounds.height];
  }
  setContentSize(width, height) {
    this.bounds.width = width;
    this.bounds.height = height;
  }
  setBounds(bounds) {
    this.bounds = { ...bounds };
  }
  destroy() {
    if (this.destroyed) return;
    this.destroyed = true;
    this.emit('closed');
  }
}

function createFakeGuest(id = 1) {
  const guest = Object.assign(new EventEmitter(), {
    id,
    destroyed: false,
    focused: false,
    audible: false,
    throttled: false,
    url: 'https://example.test/',
    isDestroyed() {
      return this.destroyed;
    },
    isOffscreen: () => false,
    isFocused() {
      return this.focused;
    },
    isCurrentlyAudible() {
      return this.audible;
    },
    setBackgroundThrottling(value) {
      this.throttled = value;
    },
    startPainting() {},
    stopPainting() {},
    invalidate() {},
    getURL() {
      return this.url;
    },
    getTitle() {
      return 'Example';
    },
    close() {
      if (this.destroyed) return;
      this.destroyed = true;
      this.emit('destroyed');
    },
  });
  return guest;
}

registerHooks({
  resolve(specifier, context, next) {
    if (specifier !== 'electron') return next(specifier, context);
    const mockSource = `
      import { EventEmitter } from 'node:events';
      class FakeContentView {
        constructor() { this.children = []; }
        addChildView(view) { if (!this.children.includes(view)) this.children.push(view); }
        removeChildView(view) { const i = this.children.indexOf(view); if (i >= 0) this.children.splice(i, 1); }
      }
      export class BaseWindow extends EventEmitter {
        constructor() {
          super();
          this.destroyed = false;
          this.visible = true;
          this.bounds = { x: 0, y: 0, width: 1024, height: 768 };
          this.contentView = new FakeContentView();
        }
        isDestroyed() { return this.destroyed; }
        isVisible() { return this.visible; }
        isMinimized() { return false; }
        showInactive() { this.visible = true; }
        getContentSize() { return [this.bounds.width, this.bounds.height]; }
        setContentSize(width, height) { this.bounds.width = width; this.bounds.height = height; }
        setBounds(bounds) { this.bounds = { ...bounds }; }
        destroy() { if (this.destroyed) return; this.destroyed = true; this.emit('closed'); }
      }
      export class BrowserWindow extends BaseWindow {}
      export class WebContentsView {
        constructor(options = {}) {
          this.bounds = { x: 0, y: 0, width: 1024, height: 768 };
          this.bg = '#ffffff';
          this.webContents = options.webContents;
        }
        setBackgroundColor(c) { this.bg = c; }
        setBounds(b) { this.bounds = { ...b }; }
        getBounds() { return { ...this.bounds }; }
      }
      export const app = {};
      export const session = {};
      export const screen = {};
      export const webContents = {};
    `;
    return {
      url: `data:text/javascript;base64,${Buffer.from(mockSource).toString('base64')}`,
      shortCircuit: true,
    };
  },
});

const { createBrowserGuestCdp } = await import('./cdp.ts');
const { BrowserGuestStateStore } = await import('./host-state.ts');
const { createBrowserCommandQueue } = await import('./command-queue.ts');
const { createFocusSpamGuard } = await import('./focus-guard.ts');
const { createBrowserSurfaceRequests } = await import('./guest-surface-requests.ts');
const { createBrowserPagePower, reclaimIdleUserSessions } = await import('./page-power.ts');
const { createBackgroundReclaimer } = await import('./background-reclaim.ts');
const { createBrowserBackgroundPages } = await import('./guest-background-pages.ts');
const { createBrowserNativeViews } = await import('./native-view.ts');
const { createBrowserPageWindow } = await import('./page-window.ts');
const { BrowserSessionRegistry } = await import('./session-registry.ts');
const { BACKGROUND_PAGE_IDLE_MS, FINISHED_TURN_PAGE_IDLE_MS, IDLE_RELEASE_MS } = await import('./tab-policy.ts');

test('CDP teardown guard cleanly rejects in-flight root and child commands when a page closes without unhandled rejections', async () => {
  const unhandled = [];
  const onUnhandled = (reason) => unhandled.push(reason);
  process.on('unhandledRejection', onUnhandled);
  try {
    const state = new BrowserGuestStateStore();
    let attached = false;
    let destroyed = false;
    const debug = Object.assign(new EventEmitter(), {
      isAttached: () => attached,
      attach: () => {
        attached = true;
      },
      detach: () => {
        attached = false;
      },
      sendCommand: (method) => {
        if (method === 'Runtime.evaluate' || method === 'DOM.getDocument') {
          // Simulate Chromium hanging on a closing guest without ever answering.
          return new Promise(() => {});
        }
        return Promise.resolve({});
      },
    });
    const guest = Object.assign(new EventEmitter(), {
      debugger: debug,
      isDestroyed: () => destroyed,
      getURL: () => 'https://site.example/',
    });
    const cdp = createBrowserGuestCdp({
      state,
      interceptFetchPatterns: () => [],
      matchInterceptRule: () => undefined,
    });
    await cdp.guestDebugger(guest);
    state.for(guest).cdpSessions.set('child-1', {
      type: 'iframe',
      url: 'https://frame.example/',
      frameId: 'f1',
      ready: Promise.resolve(),
    });

    const rootPending = cdp.sendCdp(guest, debug, 'Runtime.evaluate', { expression: '1+1' }, 30_000);
    const childPending = cdp.sendCdp(guest, debug, 'DOM.getDocument', {}, 30_000, undefined, 'child-1');

    // Close the page while both commands are in flight (without emitting debugger detach first).
    destroyed = true;
    guest.emit('destroyed');

    await assert.rejects(rootPending, /browser page is unavailable/);
    await assert.rejects(childPending, /browser page is unavailable/);
    assert.equal(state.isTearingDown(guest), true);

    // Late CDP events after destruction must be ignored safely without throwing.
    debug.emit('message', {}, 'Runtime.consoleAPICalled', {
      type: 'log',
      args: [{ type: 'string', value: 'late' }],
    });

    // Sending new commands against the destroyed guest rejects cleanly without invoking sendCommand.
    await assert.rejects(cdp.sendCdp(guest, debug, 'Page.reload', {}, 1_000), /browser page is unavailable/);

    await new Promise((r) => setImmediate(r));
    assert.deepEqual(unhandled, []);
  } finally {
    process.off('unhandledRejection', onUnhandled);
  }
});

test('CDP dispatch catches synchronous sendCommand throws and detach tolerates throwing debugger', async () => {
  const state = new BrowserGuestStateStore();
  let attached = true;
  const debug = Object.assign(new EventEmitter(), {
    isAttached: () => attached,
    attach: () => {
      attached = true;
    },
    detach: () => {
      throw new Error('Object has been destroyed');
    },
    sendCommand: () => {
      throw new Error('Debugger is not attached');
    },
  });
  const guest = Object.assign(new EventEmitter(), {
    debugger: debug,
    isDestroyed: () => false,
    getURL: () => 'https://site.example/',
  });
  const cdp = createBrowserGuestCdp({
    state,
    interceptFetchPatterns: () => [],
    matchInterceptRule: () => undefined,
  });

  await assert.rejects(cdp.sendCdp(guest, debug, 'Page.reload', {}, 1_000), /Debugger is not attached/);
  await assert.doesNotReject(() => cdp.detach(guest));
  assert.equal(state.isTearingDown(guest), true);
});

test('command queue cancelPage cleanly aborts queued and active commands on page close', async () => {
  const started = Promise.withResolvers();
  const queue = createBrowserCommandQueue({
    chains: new Map(),
    pendingReads: new Map(),
    sessionId: () => 'sess-1',
    backgroundEntryByPageId: () => null,
    run: async (_command, signal) => {
      started.resolve();
      await new Promise((_resolve, reject) => {
        signal?.addEventListener('abort', () => reject(signal.reason), { once: true });
      });
      return { text: 'unreachable' };
    },
    bounded: async (work) => await work,
    readOnlyActions: new Set(['read']),
    commandTimeoutMs: 30_000,
  });

  const active = queue.executeSerialized({ action: 'click', session_id: 'sess-1' });
  const queued = queue.executeSerialized({ action: 'fill', session_id: 'sess-1' });
  await started.promise;

  const cancelled = queue.cancelPage({ action: 'close_tab', session_id: 'sess-1' }, 'browser tab closed');
  assert.equal(cancelled, 2);
  await assert.rejects(active, /browser tab closed/);
  await assert.rejects(queued, /browser tab closed/);
});

test('focus-spam guard debounces rapid repeats, suppresses burst spam, and never blocks reveal wait', async () => {
  let now = 10_000;
  const guard = createFocusSpamGuard({
    minIntervalMs: 150,
    windowMs: 1_000,
    maxRequests: 3,
    cooldownMs: 2_000,
    now: () => now,
  });

  let applied = 0;
  assert.equal(guard.requestFocus('tab-1', () => (applied += 1)).status, 'allowed');
  assert.equal(applied, 1);

  // Within minIntervalMs -> debounced without invoking applyFocus.
  now += 50;
  assert.equal(guard.requestFocus('tab-1', () => (applied += 1)).status, 'debounced');
  assert.equal(applied, 1);

  // Past minIntervalMs -> allowed (3rd attempt in window).
  now += 200;
  assert.equal(guard.requestFocus('tab-1', () => (applied += 1)).status, 'allowed');
  assert.equal(applied, 2);

  // 4th attempt inside 1000ms window exceeds maxRequests=3 -> enters suppression cooldown.
  now += 200;
  const burst = guard.requestFocus('tab-1', () => (applied += 1));
  assert.equal(burst.status, 'suppressed');
  assert.equal(guard.isSuppressed('tab-1'), true);
  assert.equal(guard.shouldSkipFocusWait('tab-1'), true);
  assert.equal(applied, 2);

  // Unfocused OS window skips focus wait even for a fresh target.
  assert.equal(
    guard.shouldSkipFocusWait('tab-2', () => false),
    true
  );
  assert.equal(
    guard.shouldSkipFocusWait('tab-2', () => true),
    false
  );

  // Cooldown expires and requests are admitted again.
  now += 2_500;
  assert.equal(guard.isSuppressed('tab-1'), false);
  assert.equal(guard.requestFocus('tab-1', () => (applied += 1)).status, 'allowed');
  assert.equal(applied, 3);
});

test('revealPage skips waiting on OS window focus when focus requests are spammed', async () => {
  let now = 50_000;
  const focusGuard = createFocusSpamGuard({
    minIntervalMs: 150,
    windowMs: 1_000,
    maxRequests: 2,
    cooldownMs: 2_000,
    now: () => now,
  });
  const sessions = new BrowserSessionRegistry();
  const state = new BrowserGuestStateStore();
  const guest = createFakeGuest(11);
  sessions.registerVisibleGuest(guest);
  sessions.bindVisibleGuest('s1', guest.id, true);

  const sentIpc = [];
  let waitCalls = 0;
  const shell = {
    isDestroyed: () => false,
    webContents: {
      isDestroyed: () => false,
      send: (channel, payload) => sentIpc.push({ channel, payload }),
    },
  };
  const surfaces = createBrowserSurfaceRequests({
    window: shell,
    sessions,
    state,
    focusGuard,
    waitUntilShown: async () => {
      waitCalls += 1;
      return true;
    },
  });

  // First reveal proceeds normally and awaits display settle.
  assert.equal(await surfaces.revealPage('s1', guest), 'shown');
  assert.equal(waitCalls, 1);
  assert.equal(sentIpc.length, 1);

  // Immediate spam reveal does NOT send duplicate IPC and does NOT wait on OS focus/display.
  now += 20;
  assert.equal(await surfaces.revealPage('s1', guest), 'pending');
  assert.equal(waitCalls, 1, 'debounced focus spam never waits on OS window focus');
  assert.equal(sentIpc.length, 1);
});

test('hidden view resting throttles idle pages, preserves scroll position, and keeps audio/WebRTC/PiP awake', async () => {
  const displayed = new Set();
  const calls = new Set();
  const pips = new Set();
  const scrollByGuest = new Map();
  const restored = [];
  const rested = [];
  const woken = [];

  const power = createBrowserPagePower({
    isDisplayed: (g) => displayed.has(g),
    hasActiveMediaCall: (g) => calls.has(g),
    isInPictureInPicture: (g) => pips.has(g),
    captureScrollPosition: (g) => scrollByGuest.get(g) ?? null,
    restoreScrollPosition: (g, pos) => {
      restored.push({ id: g.id, ...pos });
    },
    onRest: (g) => rested.push(g.id),
    onWake: (g) => woken.push(g.id),
  });

  const makeGuest = (id) => ({
    id,
    destroyed: false,
    audible: false,
    log: [],
    isDestroyed() {
      return this.destroyed;
    },
    isOffscreen: () => true,
    isCurrentlyAudible() {
      return this.audible;
    },
    setBackgroundThrottling(v) {
      this.log.push(`throttle:${v}`);
    },
    startPainting() {
      this.log.push('start');
    },
    stopPainting() {
      this.log.push('stop');
    },
    invalidate() {
      this.log.push('invalidate');
    },
  });

  // 1. Plain hidden view rests and preserves/restores scroll position across rest->wake.
  const reader = makeGuest(1);
  displayed.add(reader);
  scrollByGuest.set(reader, { x: 12, y: 840 });
  power.track(reader);
  assert.equal(power.isResting(reader), false);

  displayed.delete(reader);
  power.refresh(reader);
  assert.equal(power.isResting(reader), true);
  assert.deepEqual(power.savedScrollPosition(reader), { x: 12, y: 840 });
  assert.deepEqual(rested, [1]);

  displayed.add(reader);
  power.refresh(reader);
  assert.equal(power.isResting(reader), false);
  assert.deepEqual(restored, [{ id: 1, x: 12, y: 840 }]);
  assert.deepEqual(woken, [1]);

  // 2. Hidden view with active audio stays awake (never rested).
  const music = makeGuest(2);
  music.audible = true;
  power.track(music);
  assert.equal(power.preservationReason(music), 'audio');
  assert.equal(power.isResting(music), false);
  assert.deepEqual(music.log, ['throttle:false', 'start', 'invalidate']);
  // Once audio stops, resting takes effect.
  music.audible = false;
  power.refresh(music);
  assert.equal(power.preservationReason(music), null);
  assert.equal(power.isResting(music), true);

  // 3. Hidden view with active WebRTC/media call stays awake.
  const meeting = makeGuest(3);
  calls.add(meeting);
  power.track(meeting);
  assert.equal(power.preservationReason(meeting), 'webrtc');
  assert.equal(power.isResting(meeting), false);

  // 4. Hidden view in Picture-in-Picture stays awake.
  const video = makeGuest(4);
  pips.add(video);
  power.track(video);
  assert.equal(power.preservationReason(video), 'pip');
  assert.equal(power.isResting(video), false);
});

test('idle session reclaim and background reclaimer never evict active audio, WebRTC call, or PiP pages', () => {
  const sessions = new BrowserSessionRegistry();
  const origin = Date.now();
  const closed = [];
  const mediaCalls = new Set();
  const pipPages = new Set();

  const makePage = (id, audible = false) => ({
    id,
    audible,
    isDestroyed: () => false,
    isOffscreen: () => true,
    isCurrentlyAudible() {
      return this.audible;
    },
    setBackgroundThrottling() {},
    startPainting() {},
    stopPainting() {},
    invalidate() {},
  });

  // Background reclaimer preserves audio, WebRTC, and PiP pages while reclaiming plain idle pages.
  const reclaimer = createBackgroundReclaimer({
    sessions,
    now: () => origin,
    isBackgroundBusy: () => false,
    holdsUnfinishedWork: () => false,
    hasActiveMedia: (_sid, g) => mediaCalls.has(g) || pipPages.has(g),
    close: (sid, name, entry) => {
      closed.push(`${sid}/${name}`);
      sessions.deleteBackgroundPage(sid, name, entry);
    },
  });

  const addBg = (sid, name, g) => {
    sessions.setBackgroundPage(sid, name, {
      window: { isDestroyed: () => false },
      guest: g,
      lastUsedAt: 100,
      kind: 'agent',
    });
    sessions.beginTurn(sid, 1);
    sessions.finishTurn(sid, 1, origin);
  };

  addBg('audio', 'a', makePage(1, true));
  const rtcGuest = makePage(2, false);
  mediaCalls.add(rtcGuest);
  addBg('webrtc', 'b', rtcGuest);
  const pipGuest = makePage(3, false);
  pipPages.add(pipGuest);
  addBg('pip', 'c', pipGuest);
  addBg('idle', 'd', makePage(4, false));

  reclaimer.sweep(origin + Math.max(FINISHED_TURN_PAGE_IDLE_MS, BACKGROUND_PAGE_IDLE_MS) + 1_000);
  assert.deepEqual(closed, ['idle/d']);

  // Session reclaim preserves sessions with active audio, WebRTC, or PiP.
  const unloaded = [];
  const power = createBrowserPagePower({
    isDisplayed: () => false,
    hasActiveMediaCall: (g) => mediaCalls.has(g),
    isInPictureInPicture: (g) => pipPages.has(g),
  });
  for (const sid of ['audio', 'webrtc', 'pip']) {
    for (const [, entry] of sessions.backgroundPages(sid)) power.track(entry.guest);
  }
  const plain = makePage(5, false);
  sessions.registerVisibleGuest(plain);
  sessions.bindVisibleGuest('plain', 5, true);
  power.track(plain);

  reclaimIdleUserSessions({
    sessions,
    power,
    isBackgroundBusy: () => false,
    holdsPage: () => false,
    hasPreservedMedia: (g) => mediaCalls.has(g) || pipPages.has(g),
    downloading: () => false,
    unload: (sid) => unloaded.push(sid),
    now: origin + IDLE_RELEASE_MS + 60_000,
  });
  assert.deepEqual(unloaded, ['plain']);
});

test('guest-background-pages marks tearingDown before destroying window and preserves media pages', () => {
  const sessions = new BrowserSessionRegistry();
  const state = new BrowserGuestStateStore();
  let tearingDownAtDestroy = false;
  const guest = createFakeGuest(42);
  const win = Object.assign(new EventEmitter(), {
    destroyed: false,
    isDestroyed() {
      return this.destroyed;
    },
    destroy() {
      tearingDownAtDestroy = state.isTearingDown(guest);
      this.destroyed = true;
      this.emit('closed');
    },
  });
  const bg = createBrowserBackgroundPages(
    {
      sessions,
      state,
      isBackgroundBusy: () => false,
    },
    {
      create: () => ({ window: win, guest }),
      initialize: () => {},
    }
  );
  const entry = bg.ensureOffscreen('s1', 'work');
  // Active PiP protects background page from sweep.
  state.for(guest).pictureInPicture = true;
  bg.sweep(Date.now() + BACKGROUND_PAGE_IDLE_MS + 10_000);
  assert.equal(win.isDestroyed(), false);

  bg.close('s1', 'work', entry);
  assert.equal(tearingDownAtDestroy, true);
  assert.equal(win.isDestroyed(), true);
});

test('native view rests parked views with scroll preservation, protects audio/WebRTC/PiP, guards focus spam, and survives teardown', () => {
  const shell = new FakeBaseWindow();
  let shellFocusCount = 0;
  shell.webContents = Object.assign(new EventEmitter(), {
    isDestroyed: () => false,
    getZoomFactor: () => 1,
    focus: () => {
      shellFocusCount += 1;
    },
    sendInputEvent: () => {},
  });

  const state = new BrowserGuestStateStore();
  const guest = createFakeGuest(77);
  const { window: pageWin } = createBrowserPageWindow({}, true, guest);
  const scrollPos = { x: 0, y: 420 };
  const restoredScroll = [];

  let clock = 1_000;
  const focusGuard = createFocusSpamGuard({
    minIntervalMs: 200,
    windowMs: 1_000,
    maxRequests: 2,
    cooldownMs: 2_000,
    now: () => clock,
  });

  const views = createBrowserNativeViews({
    shell,
    currentGuest: () => guest,
    humanInput: () => {},
    hasPreservedMedia: (g) => state.hasPreservedMedia(g),
    captureScrollPosition: () => scrollPos,
    restoreScrollPosition: (_g, pos) => restoredScroll.push(pos),
    focusGuard,
  });

  // Initial watch parks and rests the hidden view, capturing scroll position.
  views.watch(guest);
  assert.equal(views.isResting(guest), true);
  assert.equal(guest.throttled, true);
  assert.deepEqual(views.savedScrollPosition(guest), { x: 0, y: 420 });

  // Presenting adopts the view into shell, wakes it, and restores scroll position.
  assert.equal(views.present('s1', { x: 0, y: 0, width: 800, height: 600 }), true);
  assert.equal(views.isResting(guest), false);
  assert.equal(guest.throttled, false);
  assert.deepEqual(restoredScroll, [{ x: 0, y: 420 }]);
  assert.equal(shell.contentView.children.length, 1);

  // Repeated focus-return during rapid park/present cycles is debounced by focusGuard.
  guest.focused = true;
  views.present('s1', null);
  assert.equal(shellFocusCount, 1);
  clock += 50;
  views.present('s1', { x: 0, y: 0, width: 800, height: 600 });
  guest.focused = true;
  views.present('s1', null);
  assert.equal(shellFocusCount, 1, 'rapid focus-return spam was debounced');

  // Active audio/WebRTC/PiP prevents resting when parked.
  state.for(guest).activeMediaCall = true;
  views.present('s1', { x: 0, y: 0, width: 800, height: 600 });
  views.present('s1', null);
  assert.equal(views.isResting(guest), false);
  assert.equal(guest.throttled, false);

  // Re-adopt and destroy the guest while adopted: detaches cleanly from shell without throwing.
  state.for(guest).activeMediaCall = false;
  assert.equal(views.present('s1', { x: 0, y: 0, width: 800, height: 600 }), true);
  assert.equal(shell.contentView.children.length, 1);
  assert.doesNotThrow(() => {
    guest.close();
  });
  assert.equal(shell.contentView.children.length, 0);
  assert.equal(pageWin.isDestroyed(), true);
  assert.equal(views.isResting(guest), false);
  assert.doesNotThrow(() => shell.destroy());
});
