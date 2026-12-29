import assert from 'node:assert/strict';
import test from 'node:test';

import { createTurnAttention } from './turn-attention.ts';

function attention({ focused = false, allows = () => true } = {}) {
  const flashes = [];
  const bounces = [];
  const asked = [];
  const instance = createTurnAttention({
    isFocused: () => focused,
    flashFrame: (flag) => flashes.push(flag),
    bounceDock: () => bounces.push(true),
    allows: (sessionId) => {
      asked.push(sessionId);
      return allows(sessionId);
    },
  });
  const finish = (sessionId = 's1') => {
    instance.onSnapshot({ sessionId, busy: true });
    instance.onSnapshot({ sessionId, busy: false });
  };
  return { instance, flashes, bounces, asked, finish };
}

test('a finished turn in an unfocused window flashes and bounces; focus clears it', () => {
  const a = attention();
  a.finish();
  assert.deepEqual(a.flashes, [true]);
  assert.equal(a.bounces.length, 1);
  assert.deepEqual(a.asked, ['s1']);
  a.instance.onFocus();
  assert.deepEqual(a.flashes, [true, false]);
});

test('this PC’s preferences can withhold the flash for that session', () => {
  const a = attention({ allows: (sessionId) => sessionId !== 'muted' });
  a.finish('muted');
  assert.deepEqual(a.flashes, []);
  assert.equal(a.bounces.length, 0);
  a.instance.onFocus();
  assert.deepEqual(a.flashes, [], 'nothing to clear');
  a.finish('open');
  assert.deepEqual(a.flashes, [true]);
});

test('a focused window neither flashes nor asks', () => {
  const a = attention({ focused: true });
  a.finish();
  assert.deepEqual(a.flashes, []);
  assert.deepEqual(a.asked, []);
});

test('commandBusy finish triggers attention, switching sessions does not falsely flash, and dock bounce cancels on focus', () => {
  const flashes = [];
  const cancelledBounces = [];
  const instance = createTurnAttention({
    isFocused: () => false,
    flashFrame: (flag) => flashes.push(flag),
    bounceDock: () => 42,
    cancelBounce: (id) => cancelledBounces.push(id),
    allows: () => true,
  });

  // Switching from busy s1 to idle s2 must NOT trigger a false turn-finished flash for s2.
  instance.onSnapshot({ sessionId: 's1', busy: true });
  instance.onSnapshot({ sessionId: 's2', busy: false });
  assert.deepEqual(flashes, []);

  // Finishing commandBusy in the same session flashes and records bounce ID, cleared on focus.
  instance.onSnapshot({ sessionId: 's2', commandBusy: true });
  instance.onSnapshot({ sessionId: 's2', commandBusy: false });
  assert.deepEqual(flashes, [true]);
  instance.onFocus();
  assert.deepEqual(flashes, [true, false]);
  assert.deepEqual(cancelledBounces, [42]);
});
