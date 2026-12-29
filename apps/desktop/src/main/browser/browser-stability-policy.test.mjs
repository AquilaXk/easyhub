import assert from 'node:assert/strict';
import { EventEmitter } from 'node:events';
import { registerHooks } from 'node:module';
import test from 'node:test';

registerHooks({
  resolve(specifier, context, next) {
    return specifier === 'electron'
      ? {
          url: 'data:text/javascript,export class BaseWindow {}; export class BrowserWindow {}; export class WebContentsView {}; export const Menu={buildFromTemplate:(t)=>({template:t,popup(){}})}; export const app={}; export const session={}; export const screen={}; export const webContents={};',
          shortCircuit: true,
        }
      : next(specifier, context);
  },
});

const { createBrowserActionApproval, isPaymentOrderControlName } = await import('./action-approval.ts');
const { recoverBrowserRef, createBrowserRefSet } = await import('./ref-recovery.ts');
const { formatConsoleArguments } = await import('./console-format.ts');
const { BrowserConsoleLedger } = await import('./console.ts');
const { onConsoleApiCalled } = await import('./cdp-events-console.ts');
const { BrowserGuestStateStore } = await import('./host-state.ts');
const { createGuestDebuggerAttachment } = await import('./cdp-debugger-attach.ts');
const { createBrowserPagePower } = await import('./page-power.ts');
const { createBrowserDisplayCapture } = await import('./display-capture.ts');
const { createBrowserCommandQueue } = await import('./command-queue.ts');
const { buildNativePopupMenuTemplate } = await import('./native-select-menu.ts');
const { isAppReservedShortcut } = await import('./native-view.ts');

test('payment-only approval gates payment/order buttons and ref-named payment controls, never non-payment buttons', async () => {
  assert.equal(isPaymentOrderControlName('Place order'), true);
  assert.equal(isPaymentOrderControlName('Pay $19.99'), true);
  assert.equal(isPaymentOrderControlName('결제하기'), true);
  assert.equal(isPaymentOrderControlName('주문 확정'), true);
  assert.equal(isPaymentOrderControlName('Send'), false);
  assert.equal(isPaymentOrderControlName('Post comment'), false);

  const asked = [];
  const approval = createBrowserActionApproval({
    ask: async (request) => {
      asked.push(request);
      return true;
    },
  });
  const target = () => ({ url: 'https://shop.example/checkout', identity: 'p1:1' });
  // Clicking a payment button via ref triggers approval via refName lookup.
  await approval.approve(
    { action: 'click', ref: 'p1-s1-e7' },
    target,
    undefined,
    undefined,
    undefined,
    async () => false,
    { refName: (ref) => (ref === 'p1-s1-e7' ? 'Confirm order' : undefined) }
  );
  // Clicking a non-payment ref does not ask.
  await approval.approve(
    { action: 'click', ref: 'p1-s1-e8' },
    target,
    undefined,
    undefined,
    undefined,
    async () => false,
    { refName: (ref) => (ref === 'p1-s1-e8' ? 'Send message' : undefined) }
  );
  assert.equal(asked.length, 1);
  assert.equal(asked[0].payment, true);
  assert.deepEqual(asked[0].kinds, ['post']);
});

test('stale ref recovery matches uniquely across hash changes, whitespace normalization, and href tweaks without guessing when ambiguous', () => {
  const before = createBrowserRefSet({
    snapshotId: 'p1-s1',
    url: 'https://shop.example/checkout#step1',
    viewportWidth: 1280,
    viewportHeight: 900,
    elements: [
      { ref: 'p1-s1-e1', role: 'button', name: 'Place  order', href: '' },
      { ref: 'p1-s1-e2', role: 'link', name: 'Details', href: 'https://shop.example/item?v=1' },
      { ref: 'p1-s1-e3', role: 'button', name: 'Remove', href: '' },
    ],
  });
  const fresh = createBrowserRefSet({
    snapshotId: 'p1-s2',
    url: 'https://shop.example/checkout#step2',
    viewportWidth: 1280,
    viewportHeight: 900,
    elements: [
      { ref: 'p1-s2-e10', role: 'button', name: 'Place order', href: '' },
      { ref: 'p1-s2-e11', role: 'link', name: 'Details', href: 'https://shop.example/item?v=2' },
      { ref: 'p1-s2-e12', role: 'button', name: 'Remove', href: '' },
      { ref: 'p1-s2-e13', role: 'button', name: 'Remove', href: '' },
    ],
  });
  assert.equal(recoverBrowserRef(before.refs.get('p1-s1-e1'), fresh).ref, 'p1-s2-e10');
  assert.equal(recoverBrowserRef(before.refs.get('p1-s1-e2'), fresh).ref, 'p1-s2-e11');
  const ambiguous = recoverBrowserRef(before.refs.get('p1-s1-e3'), fresh);
  assert.equal(ambiguous.ref, undefined);
  assert.match(ambiguous.reason, /ambiguous/);
});

test('console formatting masks secrets per argument BEFORE budget truncation and flood guard mutes until next navigation', () => {
  const secret = 'SUPER_SECRET_TOKEN_987654321';
  const formatted = formatConsoleArguments(
    [
      { type: 'string', value: `${'a'.repeat(500)}${secret}${'b'.repeat(500)}` },
      { type: 'string', value: `second ${secret}` },
    ],
    {
      sanitize: (value) => value.replaceAll(secret, '[REDACTED]'),
      maxArgChars: 600,
      maxTotalChars: 700,
    }
  );
  assert.doesNotMatch(formatted, /SUPER_SECRET_TOKEN/);
  assert.match(formatted, /\[REDACTED\]/);

  // Flood muting triggers once and unmutes on clearDocument (next committed navigation).
  const now = 10_000;
  const ledger = new BrowserConsoleLedger((v) => v, { floodLimit: 3, floodWindowMs: 1_000, now: () => now });
  assert.equal(ledger.trackPageMessage(), 'ok');
  assert.equal(ledger.trackPageMessage(), 'ok');
  assert.equal(ledger.trackPageMessage(), 'ok');
  assert.equal(ledger.trackPageMessage(), 'tripped');
  assert.equal(ledger.isMuted(), true);
  assert.equal(ledger.trackPageMessage(), 'muted');
  assert.match(ledger.format('all', '', 10), /muted after message flood/);

  // Committed navigation unmutes.
  ledger.clearDocument();
  assert.equal(ledger.isMuted(), false);
  assert.equal(ledger.trackPageMessage(), 'ok');

  // CDP console handler calls onFlood once when flooded.
  const state = new BrowserGuestStateStore();
  const guest = {};
  state.rememberSecret(guest, secret);
  let floodCalls = 0;
  for (let i = 0; i < 210; i += 1) {
    onConsoleApiCalled(
      state,
      guest,
      { type: 'log', args: [{ type: 'string', value: `msg ${i} ${secret}` }] },
      undefined,
      () => {
        floodCalls += 1;
      }
    );
  }
  assert.equal(floodCalls, 1);
  assert.equal(state.for(guest).console.isMuted(), true);
  assert.doesNotMatch(state.for(guest).console.format('all', '', 200), /SUPER_SECRET_TOKEN/);
  state.commitDocument(guest);
  assert.equal(state.for(guest).console.isMuted(), false);
});

test('debugger detaches cleanly on renderer crash (render-process-gone)', async () => {
  const state = new BrowserGuestStateStore();
  let attached = false;
  let detachCount = 0;
  const cdp = Object.assign(new EventEmitter(), {
    isAttached: () => attached,
    attach: () => {
      attached = true;
    },
    detach: () => {
      attached = false;
      detachCount += 1;
    },
  });
  const guest = Object.assign(new EventEmitter(), {
    isDestroyed: () => false,
    getURL: () => 'https://site.example/',
    debugger: cdp,
  });
  const attachment = createGuestDebuggerAttachment({
    state,
    onCdpEvent() {},
    initializeTargetSession: async () => {},
  });
  await attachment.guestDebugger(guest);
  assert.equal(attached, true);
  guest.emit('render-process-gone', {}, { reason: 'crashed', exitCode: 11 });
  assert.equal(detachCount, 1);
  assert.equal(attached, false);
  assert.match(state.for(guest).fault, /renderer crashed/);
});

test('teardown skips throttling/painting updates and screenshot capture', async () => {
  let throttleCalls = 0;
  let captureCalls = 0;
  let tearingDown = false;
  const guest = {
    isDestroyed: () => false,
    isOffscreen: () => true,
    setBackgroundThrottling: () => {
      throttleCalls += 1;
    },
    startPainting() {},
    stopPainting() {},
    invalidate() {},
    capturePage: async () => {
      captureCalls += 1;
      throw new Error('should not be called');
    },
  };
  const power = createBrowserPagePower({
    isDisplayed: () => true,
    isTearingDown: () => tearingDown,
  });
  power.refresh(guest);
  assert.equal(throttleCalls, 1);
  tearingDown = true;
  power.refresh(guest);
  assert.equal(throttleCalls, 1, 'throttling skipped during teardown');

  const capture = createBrowserDisplayCapture(true, () => tearingDown);
  await assert.rejects(capture(guest, 'doc-1'), /tearing down/);
  assert.equal(captureCalls, 0);
});

test('command queue waits for active user interaction before reads and aborts mutations if user interacted since last observation', async (t) => {
  let clock = 1_000;
  t.mock.method(performance, 'now', () => clock);
  const events = [];
  const queue = createBrowserCommandQueue({
    chains: new Map(),
    pendingReads: new Map(),
    sessionId: () => 'owner',
    backgroundEntryByPageId: () => null,
    run: async (command) => {
      events.push(command.action);
      return { text: 'ok' };
    },
    bounded: async (work) => await work,
    readOnlyActions: new Set(['read']),
    commandTimeoutMs: 42_000,
  });

  // Start an active local interaction (held), enqueue a read; read waits until local interaction finishes.
  const releaseHold = queue.holdLocal({ action: 'remote_control' });
  const pendingRead = queue.executeSerialized({ action: 'read' });
  await new Promise((resolve) => setImmediate(resolve));
  assert.deepEqual(events, [], 'read waited while user interaction was active');

  // Release hold and advance clock past quiet window.
  releaseHold();
  clock += 1_100;
  // Wake the waiter timer cleanly by releasing/expiring.
  await pendingRead;
  assert.deepEqual(events, ['read']);

  // Now user interacts again and goes idle; a mutation BEFORE a new observation MUST abort.
  queue.interruptForLocal({ action: 'remote_control' });
  clock += 1_500;
  await assert.rejects(
    queue.executeSerialized({ action: 'click' }),
    /interacted with the page since the last observation/
  );
  // After observing again, mutations succeed.
  await queue.executeSerialized({ action: 'snapshot' });
  await queue.executeSerialized({ action: 'click' });
  assert.deepEqual(events, ['read', 'snapshot', 'click']);
});

test('native select/datalist popup template builds optgroups and app shortcuts classify cleanly', () => {
  const selected = [];
  const template = buildNativePopupMenuTemplate(
    {
      kind: 'select',
      rect: { x: 10, y: 20, width: 100, height: 24 },
      options: [
        { index: 0, label: 'Apple', value: 'apple', disabled: false, selected: true, group: 'Fruits' },
        { index: 1, label: 'Banana', value: 'banana', disabled: true, selected: false, group: 'Fruits' },
        { index: 2, label: 'Carrot', value: 'carrot', disabled: false, selected: false, group: 'Veggies' },
      ],
    },
    (opt) => selected.push(opt.value)
  );
  assert.equal(template[0].label, 'Fruits');
  assert.equal(template[0].enabled, false);
  assert.equal(template[1].type, 'radio');
  assert.equal(template[1].checked, true);
  assert.equal(template[2].enabled, false);
  assert.equal(template[3].type, 'separator');
  assert.equal(template[4].label, 'Veggies');
  template[5].click();
  assert.deepEqual(selected, ['carrot']);

  assert.equal(
    isAppReservedShortcut({ type: 'keyDown', key: 'k', control: true, meta: false, shift: false, alt: false }),
    true
  );
  assert.equal(
    isAppReservedShortcut({ type: 'keyDown', key: 'P', control: true, meta: false, shift: true, alt: false }),
    true
  );
  assert.equal(
    isAppReservedShortcut({ type: 'keyDown', key: 'F11', control: false, meta: false, shift: false, alt: false }),
    true
  );
  assert.equal(
    isAppReservedShortcut({ type: 'keyDown', key: 'a', control: true, meta: false, shift: false, alt: false }),
    false
  );
});
