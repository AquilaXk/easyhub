import assert from 'node:assert/strict';
import test from 'node:test';

const { draftAskingMore } = await import('./composer-room-ask.tsx');

test('picking another agent keeps the targets a comma already lists', () => {
  assert.equal(draftAskingMore('/ask a,  b, c', 'd'), '/ask a,  b, d ');
  assert.equal(draftAskingMore('/ask a', 'd'), '/ask d ');
});

test('a long list of targets followed by a space-separated message does not backtrack exponentially', () => {
  const draft = `/ask ${'a, '.repeat(40)}b c`;
  const started = performance.now();
  draftAskingMore(draft, 'd');
  assert.ok(performance.now() - started < 250, 'the /ask pattern stays linear on a draft it cannot match as a target list');
});
