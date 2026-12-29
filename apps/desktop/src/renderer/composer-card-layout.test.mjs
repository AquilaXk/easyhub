import assert from 'node:assert/strict';
import test from 'node:test';
import {
  CARD_RETURN_ROOM,
  createLayoutOscillationGuard,
  MAX_LAYOUT_TRANSITIONS,
  wantsCard,
} from './composer-card-layout.ts';

test('wantsCard applies hysteresis room before returning from card to one-line layout', () => {
  assert.equal(wantsCard(400, 400, false), false);
  assert.equal(wantsCard(401, 400, false), true);
  // Once in card layout, requires CARD_RETURN_ROOM extra space to flip back.
  assert.equal(wantsCard(400, 400 + CARD_RETURN_ROOM, true), false);
  assert.equal(wantsCard(400, 400 + CARD_RETURN_ROOM - 1, true), true);
});

test('layout oscillation guard breaks infinite boundary-width flipping by latching to card layout', () => {
  const guard = createLayoutOscillationGuard({ maxTransitions: MAX_LAYOUT_TRANSITIONS, windowMs: 250 });
  let card = false;
  let transitions = 0;
  // Simulate a pathological boundary where switching layout changes required/available back and forth.
  for (let step = 0; step < 30; step += 1) {
    const required = card ? 360 : 420;
    const available = 400;
    const next = guard.next(required, available, card, 1000 + step * 10);
    if (next !== card) transitions += 1;
    card = next;
  }
  assert.equal(guard.isLatched(), true, 'oscillation guard should latch');
  assert.equal(card, true, 'latches into safer card layout');
  assert.ok(transitions <= MAX_LAYOUT_TRANSITIONS, `stopped after ${transitions} transitions`);

  // Stays latched while width hovers near the boundary.
  assert.equal(guard.next(360, 410, true, 1500), true);
  assert.equal(guard.isLatched(), true);

  // Recovers once available width grows meaningfully past the latched width + hysteresis room.
  assert.equal(guard.next(360, 400 + CARD_RETURN_ROOM + 20, true, 1600), false);
  assert.equal(guard.isLatched(), false);
});
