import assert from 'node:assert/strict';
import test from 'node:test';
import { JSDOM } from 'jsdom';

import {
  BackLayerStack,
  bindDictationFingerDown,
  createSwipeAcceptGesture,
  MOBILE_COMPOSER_ACTIONS,
  PHONE_COMPOSER_STATUS_BAR_GAP_PX,
  prepareSidePanelFocus,
  resolveMarkdownViewDefault,
  resolveMobileLayout,
  resolvePhoneThemeTokens,
  retryInterruptedRead,
  shouldInsertNewlineOnEnter,
} from './mobile-ux.ts';
import { createManualUpdateController } from './phone-update.ts';

test('manual Update controller surfaces explicit Update action without surprise background reload', async () => {
  let applied = 0;
  const controller = createManualUpdateController({
    applyUpdate: () => {
      applied += 1;
    },
    now: () => 1_700_000_000_000,
  });

  const seen: Array<string | null> = [];
  controller.subscribe((w) => seen.push(w?.version ?? null));

  controller.notifyAvailable('0.2.1');
  // Must NOT auto-reload in background.
  assert.equal(applied, 0);
  assert.equal(controller.userTriggeredReload(), false);
  assert.equal(controller.waiting()?.version, '0.2.1');

  // Explicit manual Update click applies the update.
  assert.equal(await controller.applyManualUpdate(), true);
  assert.equal(applied, 1);
  assert.equal(controller.userTriggeredReload(), true);
  assert.equal(controller.waiting(), null);
  assert.deepEqual(seen, [null, '0.2.1', null]);
});

test('foldable & tablet layout restores desktop/tablet sidebar when unfolded and optimizes phone viewport', () => {
  const foldedPhone = resolveMobileLayout({ width: 390, height: 844, unfolded: false, hasTouch: true });
  assert.equal(foldedPhone.mode, 'phone');
  assert.equal(foldedPhone.showSidebar, false);
  assert.equal(foldedPhone.disableBackdropBlur, true);
  assert.equal(foldedPhone.statusBarComposerGapPx, PHONE_COMPOSER_STATUS_BAR_GAP_PX);
  assert.equal(foldedPhone.studioConversationLayout, true);

  const unfolded = resolveMobileLayout({ width: 720, height: 844, unfolded: true, hasTouch: true });
  assert.equal(unfolded.mode, 'desktop-tablet');
  assert.equal(unfolded.showSidebar, true);
  assert.equal(unfolded.disableBackdropBlur, false);
  assert.equal(unfolded.studioConversationLayout, false);
});

test('touch keyboard keeps Enter as newline while desktop Enter submits', () => {
  assert.equal(shouldInsertNewlineOnEnter({ key: 'Enter' }, true), true);
  assert.equal(shouldInsertNewlineOnEnter({ key: 'Enter', shiftKey: true }, true), true);
  assert.equal(shouldInsertNewlineOnEnter({ key: 'Enter', metaKey: true }, true), false);
  assert.equal(shouldInsertNewlineOnEnter({ key: 'Enter' }, false), false);
  assert.equal(shouldInsertNewlineOnEnter({ key: 'Enter', shiftKey: true }, false), true);
  assert.equal(shouldInsertNewlineOnEnter({ key: 'Enter', isComposing: true }, true), false);
});

test('Android Back overlay stack closes active overlays and sheets in LIFO order', () => {
  const closed: string[] = [];
  const stack = new BackLayerStack();
  stack.push('sidebar', () => closed.push('sidebar'));
  stack.push('sheet', () => closed.push('sheet'));
  assert.equal(stack.topId(), 'sheet');
  assert.equal(stack.handleBack(), true);
  assert.equal(stack.topId(), 'sidebar');
  assert.equal(stack.handleBack(), true);
  assert.equal(stack.handleBack(), false);
  assert.deepEqual(closed, ['sheet', 'sidebar']);
});

test('prepareSidePanelFocus blurs background composer so first tap in Android side panel works immediately', () => {
  const dom = new JSDOM(
    '<!doctype html><input id="composer" /><aside id="panel"><button id="item">Item</button></aside>'
  );
  const doc = dom.window.document;
  const composer = doc.getElementById('composer') as HTMLInputElement;
  const panel = doc.getElementById('panel') as HTMLElement;
  composer.focus();
  assert.equal(doc.activeElement, composer);

  prepareSidePanelFocus(panel, doc);
  assert.equal(doc.activeElement, panel);
});

test('swipe-right gesture accepts next-message suggestion and ignores vertical scrolls or left swipes', () => {
  let accepted = 0;
  const gesture = createSwipeAcceptGesture({
    thresholdPx: 48,
    onAccept: () => {
      accepted += 1;
    },
  });

  // Clean horizontal right swipe -> accepted.
  gesture.onTouchStart([{ clientX: 20, clientY: 100 }]);
  gesture.onTouchMove([{ clientX: 80, clientY: 108 }]);
  assert.equal(gesture.onTouchEnd([{ clientX: 90, clientY: 110 }]), true);
  assert.equal(accepted, 1);

  // Vertical scroll -> ignored.
  gesture.onTouchStart([{ clientX: 20, clientY: 100 }]);
  gesture.onTouchMove([{ clientX: 30, clientY: 170 }]);
  assert.equal(gesture.onTouchEnd([{ clientX: 80, clientY: 200 }]), false);
  assert.equal(accepted, 1);

  // Left swipe -> ignored.
  gesture.onTouchStart([{ clientX: 120, clientY: 100 }]);
  gesture.onTouchMove([{ clientX: 40, clientY: 100 }]);
  assert.equal(gesture.onTouchEnd([{ clientX: 30, clientY: 100 }]), false);
  assert.equal(accepted, 1);
});

test('phone themes, separate Copy/Undo touch icons, Markdown default view, interrupted-read retry, and finger-down dictation', async () => {
  const light = resolvePhoneThemeTokens('light');
  const dark = resolvePhoneThemeTokens('dark');
  assert.notEqual(light.terminalBg, dark.terminalBg);
  assert.notEqual(light.composerBg, dark.composerBg);

  assert.deepEqual(
    MOBILE_COMPOSER_ACTIONS.map((a) => a.id),
    ['copy', 'undo']
  );
  assert.ok(MOBILE_COMPOSER_ACTIONS.every((a) => a.minTouchTargetPx >= 44));

  assert.equal(resolveMarkdownViewDefault('source'), 'source');
  assert.equal(resolveMarkdownViewDefault('rendered'), 'rendered');
  assert.equal(resolveMarkdownViewDefault(null), 'rendered');

  // Interrupted-read auto-retry recovers after transient interruption.
  let attempts = 0;
  const data = await retryInterruptedRead(
    async () => {
      attempts += 1;
      if (attempts < 2) throw Object.assign(new Error('connection lost'), { code: 'REMOTE_CONNECTION_INTERRUPTED' });
      return 'ok';
    },
    { maxRetries: 2, delayMs: 1, sleep: async () => undefined }
  );
  assert.equal(data, 'ok');
  assert.equal(attempts, 2);

  // Finger-down dictation starts on pointerdown without waiting for click.
  const dom = new JSDOM('<!doctype html><button id="mic">Mic</button>');
  const btn = dom.window.document.getElementById('mic')!;
  const events: string[] = [];
  const unbind = bindDictationFingerDown(btn, {
    onStart: () => events.push('start'),
    onStop: () => events.push('stop'),
  });
  btn.dispatchEvent(new dom.window.Event('pointerdown'));
  assert.deepEqual(events, ['start']);
  btn.dispatchEvent(new dom.window.Event('pointerup'));
  assert.deepEqual(events, ['start', 'stop']);
  unbind();
});
