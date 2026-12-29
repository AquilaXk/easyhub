import assert from 'node:assert/strict';
import test from 'node:test';

import {
  reconcileWindowsNarrowResize,
  resolveReplayDimensions,
  TERMINAL_CURSOR_IDLE_MS,
  TerminalCursorBlinkController,
  TerminalScrollLock,
  TerminalWebglRecovery,
} from './terminal-stability.ts';

test('resolveReplayDimensions prefers recorded session dimensions over saved view state', () => {
  assert.deepEqual(resolveReplayDimensions({ cols: 112, rows: 34 }, { cols: 80, rows: 24 }), { cols: 112, rows: 34 });
  assert.deepEqual(resolveReplayDimensions({}, { cols: 96, rows: 28 }), { cols: 96, rows: 28 });
  assert.equal(resolveReplayDimensions({}, null), null);
});

test('TerminalScrollLock stays locked across resize, zoom, and window-move until explicit upward scroll', () => {
  const lock = new TerminalScrollLock();
  const term = {
    buffer: { active: { baseY: 120, viewportY: 120 } },
    scrollToBottom() {
      this.buffer.active.viewportY = this.buffer.active.baseY;
    },
    scrollToLine(line) {
      this.buffer.active.viewportY = line;
    },
  };
  assert.equal(lock.isLocked, true);

  // Reflow during resize/zoom/window-move transiently drops viewportY below baseY: lock MUST hold.
  lock.withLayoutReflow(() => {
    term.buffer.active.baseY = 140;
    term.buffer.active.viewportY = 115;
    lock.onViewportScroll(115, 140);
  });
  assert.equal(lock.isLocked, true);
  lock.applyAfterLayout(term);
  assert.equal(term.buffer.active.viewportY, 140);

  // Explicit upward user scroll unlocks and preserves reading position across subsequent resize.
  lock.onExplicitScrollUp(40);
  assert.equal(lock.isLocked, false);
  lock.applyAfterLayout(term);
  assert.equal(term.buffer.active.viewportY, 40);

  // Scrolling back to bottom re-locks.
  lock.onViewportScroll(140, 140);
  assert.equal(lock.isLocked, true);
});

test('TerminalCursorBlinkController eliminates idle and unfocused cursor-blink repaints', (t) => {
  t.mock.timers.enable({ apis: ['setTimeout'] });
  const target = { options: { cursorBlink: true } };
  const ctrl = new TerminalCursorBlinkController(target, TERMINAL_CURSOR_IDLE_MS);
  assert.equal(ctrl.blinking, false, 'starts non-blinking until active and focused');

  ctrl.setActive(true);
  assert.equal(ctrl.blinking, false, 'unfocused terminal never blinks');
  ctrl.setFocused(true);
  assert.equal(ctrl.blinking, true, 'active + focused + visible blinks');

  // Idle timeout stops cursor blink repaints.
  t.mock.timers.tick(TERMINAL_CURSOR_IDLE_MS + 10);
  assert.equal(ctrl.blinking, false, 'idle terminal stops blinking');

  // Activity resumes blinking; blur or hidden page immediately disables it.
  ctrl.noteActivity();
  assert.equal(ctrl.blinking, true);
  ctrl.setPageVisible(false);
  assert.equal(ctrl.blinking, false);
  ctrl.setPageVisible(true);
  assert.equal(ctrl.blinking, true);
  ctrl.setWindowFocused(false);
  assert.equal(ctrl.blinking, false);
  ctrl.dispose();
});

test('TerminalWebglRecovery preserves text on WebGL context loss via immediate DOM refresh and bounded re-attach', () => {
  const events = [];
  let onLossHandler = null;
  const term = {
    rows: 24,
    element: {},
    loadAddon() {
      events.push('loadAddon');
    },
    refresh(start, end) {
      events.push(`refresh:${start}-${end}`);
    },
  };
  const recovery = new TerminalWebglRecovery({
    term,
    maxRetries: 2,
    createAddon: () => ({
      onContextLoss(handler) {
        onLossHandler = handler;
        return {
          dispose() {
            events.push('lossListener.dispose');
          },
        };
      },
      clearTextureAtlas() {
        events.push('clearTextureAtlas');
      },
      dispose() {
        events.push('addon.dispose');
      },
    }),
  });

  assert.equal(recovery.enable(), true);
  // First transient context loss: disposes broken WebGL, immediately repaints DOM fallback.
  onLossHandler();
  assert.equal(recovery.activeAddon, null);
  assert.equal(recovery.isPermanentlyDisabled, false);
  assert.ok(events.includes('refresh:0-23'), 'DOM fallback repainted immediately to preserve text');

  // Bounded re-attach succeeds once.
  assert.equal(recovery.reattach(), true);
  assert.ok(recovery.activeAddon !== null);

  // Second context loss hits maxRetries and stays permanently on DOM fallback.
  onLossHandler();
  assert.equal(recovery.isPermanentlyDisabled, true);
  assert.equal(recovery.reattach(), false);
});

test('reconcileWindowsNarrowResize refreshes and keeps bottom scroll lock when narrowing on Windows', () => {
  const ops = [];
  const followUps = [];
  const term = {
    rows: 30,
    refresh(s, e) {
      ops.push(`refresh:${s}-${e}`);
    },
    scrollToBottom() {
      ops.push('scrollToBottom');
    },
  };
  assert.equal(
    reconcileWindowsNarrowResize({
      isWindows: false,
      previousCols: 120,
      nextCols: 80,
      term,
      scrollLocked: true,
    }),
    false
  );
  assert.equal(
    reconcileWindowsNarrowResize({
      isWindows: true,
      previousCols: 120,
      nextCols: 80,
      term,
      clearTextureAtlas: () => ops.push('clearAtlas'),
      scrollLocked: true,
      scheduleFollowUp: (cb) => followUps.push(cb),
    }),
    true
  );
  assert.deepEqual(ops, ['clearAtlas', 'refresh:0-29', 'scrollToBottom']);
  assert.equal(followUps.length, 1);
  followUps[0]();
  assert.equal(ops.length, 6);
});
