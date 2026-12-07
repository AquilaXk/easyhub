import assert from 'node:assert/strict';
import test from 'node:test';

const {
  PacedRevealScheduler,
  alignSurrogateBoundary,
  computePacedRevealRate,
  createPacedRevealState,
  getPacedVisibleText,
  snapPacedReveal,
  stepPacedReveal,
  syncPacedRevealSource,
} = await import('./paced-reveal-scheduler.ts');

test('initial display renders full message immediately without pacing for both settled and streaming messages', () => {
  const initialText = 'Hello world! This message was already present on initial mount.';

  const settled = createPacedRevealState(initialText, false);
  assert.equal(settled.phase, 'settled');
  assert.equal(settled.revealedChars, initialText.length);
  assert.equal(getPacedVisibleText(settled), initialText);

  const streaming = createPacedRevealState(initialText, true);
  assert.equal(streaming.phase, 'caught_up');
  assert.equal(streaming.revealedChars, initialText.length);
  assert.equal(getPacedVisibleText(streaming), initialText);
});

test('pacing preserves raw store text untouched while advancing revealed slice proportionally to backlog', () => {
  const smallBase = createPacedRevealState('', true);
  const largeBase = createPacedRevealState('', true);

  const smallText = 'a'.repeat(40);
  const largeText = 'b'.repeat(800);

  const smallPacing = syncPacedRevealSource(smallBase, smallText, true);
  const largePacing = syncPacedRevealSource(largeBase, largeText, true);

  assert.equal(smallPacing.phase, 'pacing');
  assert.equal(largePacing.phase, 'pacing');
  assert.equal(smallPacing.sourceText, smallText);
  assert.equal(largePacing.sourceText, largeText);
  assert.equal(getPacedVisibleText(smallPacing), '');
  assert.equal(getPacedVisibleText(largePacing), '');

  const rateSmall = computePacedRevealRate(40);
  const rateLarge = computePacedRevealRate(800);
  assert.ok(rateLarge > rateSmall, `expected rate(${rateLarge}) > rate(${rateSmall})`);

  const smallAfter = stepPacedReveal(smallPacing, 16);
  const largeAfter = stepPacedReveal(largePacing, 16);
  assert.ok(smallAfter.revealedChars > 0 && smallAfter.revealedChars < smallText.length);
  assert.ok(largeAfter.revealedChars > smallAfter.revealedChars, 'larger backlog advances faster per frame');
  assert.equal(largeAfter.sourceText, largeText, 'raw store source text stays intact');
  assert.equal(getPacedVisibleText(largeAfter), largeText.slice(0, largeAfter.revealedChars));
});

test('sub-character fractional carry accumulates across fast frames without stalling', () => {
  const start = syncPacedRevealSource(createPacedRevealState('', true), 'Hello world!', true);
  // At 10 chars/sec, 20ms gives 0.2 chars per tick; after 5 ticks (100ms), 1 char reveals.
  const cfg = { minCharsPerSec: 10, proportionalGainPerSec: 0, maxCharsPerSec: 10 };
  let state = start;
  for (let i = 0; i < 4; i += 1) {
    state = stepPacedReveal(state, 20, cfg);
    assert.equal(state.revealedChars, 0);
  }
  state = stepPacedReveal(state, 20, cfg);
  assert.equal(state.revealedChars, 1);
  assert.equal(getPacedVisibleText(state), 'H');
});

test('turn end snaps immediately to full source text', () => {
  const full = 'Complete assistant reply streamed in chunks. '.repeat(20);
  let state = createPacedRevealState('', true);
  state = syncPacedRevealSource(state, full, true);
  state = stepPacedReveal(state, 16);
  assert.ok(state.revealedChars < full.length, 'still mid-reveal while streaming');

  const endedViaSync = syncPacedRevealSource(state, full, false);
  assert.equal(endedViaSync.phase, 'settled');
  assert.equal(endedViaSync.revealedChars, full.length);
  assert.equal(getPacedVisibleText(endedViaSync), full);

  const endedViaSnap = snapPacedReveal(state);
  assert.equal(endedViaSnap.phase, 'settled');
  assert.equal(endedViaSnap.revealedChars, full.length);
  assert.equal(getPacedVisibleText(endedViaSnap), full);
});

test('surrogate pairs are never split across reveal boundaries', () => {
  const text = '🚀𠮷🎉end';
  // Each emoji/supplementary character is 2 UTF-16 code units.
  assert.equal(alignSurrogateBoundary(text, 1), 2);
  assert.equal(alignSurrogateBoundary(text, 3), 4);
  assert.equal(alignSurrogateBoundary(text, 5), 6);

  const cfg = { minCharsPerSec: 100, proportionalGainPerSec: 0, maxCharsPerSec: 100 };
  let state = syncPacedRevealSource(createPacedRevealState('', true), text, true);
  // 10ms * 100 chars/sec = 1 code unit -> must align to 2 code units to keep '🚀' whole.
  state = stepPacedReveal(state, 10, cfg);
  assert.equal(getPacedVisibleText(state), '🚀');
  assert.equal(state.revealedChars, 2);
});

test('rewrites clamp safely to common prefix and hostile elapsed values are sanitized', () => {
  let state = syncPacedRevealSource(createPacedRevealState('', true), 'Hello world!', true);
  state = stepPacedReveal(state, 200);
  assert.ok(state.revealedChars > 5);

  // Rewrite diverges at index 6 ("Hello there!").
  const rewritten = syncPacedRevealSource(state, 'Hello there!', true);
  assert.equal(rewritten.revealedChars, 6);
  assert.equal(getPacedVisibleText(rewritten), 'Hello ');

  // Hostile elapsed values do not produce NaN or negative offsets.
  for (const bad of [Number.NaN, -50, 0, Number.NEGATIVE_INFINITY]) {
    const unchanged = stepPacedReveal(rewritten, bad);
    assert.equal(unchanged.revealedChars, rewritten.revealedChars);
    assert.ok(Number.isFinite(unchanged.carryChars));
  }
  const huge = stepPacedReveal(rewritten, Number.POSITIVE_INFINITY);
  assert.ok(huge.revealedChars <= rewritten.sourceText.length);
  assert.ok(Number.isFinite(huge.carryChars));

  // alignSurrogateBoundary must never return NaN on non-finite offsets.
  assert.equal(alignSurrogateBoundary('abc', Number.NaN), 0);
  assert.equal(alignSurrogateBoundary('abc', Number.NEGATIVE_INFINITY), 0);
  assert.equal(alignSurrogateBoundary('abc', Number.POSITIVE_INFINITY), 3);

  // maxCharsPerSec < minCharsPerSec clamps to minCharsPerSec rather than jumping to default cap.
  assert.equal(computePacedRevealRate(500, { minCharsPerSec: 120, maxCharsPerSec: 50 }), 120);
});

test('PacedRevealScheduler tracks multiple messages, snaps on endTurn, and evicts bounded history', () => {
  const scheduler = new PacedRevealScheduler({ maxEntries: 3 });

  // First display of history message renders immediately with no backlog.
  scheduler.syncMessage('m-history', 'Historical transcript entry.', false);
  assert.equal(scheduler.getVisibleText('m-history'), 'Historical transcript entry.');
  assert.equal(scheduler.hasPendingBacklog(), false);

  // Live stream starts empty then grows -> enters pacing.
  scheduler.syncMessage('m-live', '', true);
  const fullLive = 'Streaming delta payload '.repeat(15);
  scheduler.syncMessage('m-live', fullLive, true);
  assert.equal(scheduler.hasPendingBacklog(), true);
  assert.equal(scheduler.getRawText('m-live'), fullLive);

  const tick1 = scheduler.tick(16);
  assert.deepEqual(tick1.changedIds, ['m-live']);
  assert.equal(tick1.hasPendingBacklog, true);
  assert.ok(scheduler.getVisibleText('m-live').length > 0);
  assert.ok(scheduler.getVisibleText('m-live').length < fullLive.length);

  // Turn end snaps immediately.
  const snapped = scheduler.endTurn();
  assert.deepEqual(snapped, ['m-live']);
  assert.equal(scheduler.getVisibleText('m-live'), fullLive);
  assert.equal(scheduler.hasPendingBacklog(), false);

  // Bounded eviction caps size at maxEntries (3).
  scheduler.syncMessage('m-3', 'third', false);
  scheduler.syncMessage('m-4', 'fourth', false);
  assert.equal(scheduler.size, 3);
  assert.equal(scheduler.getState('m-history'), undefined, 'oldest settled entry evicted');
  assert.equal(scheduler.getVisibleText('m-4'), 'fourth');
});
