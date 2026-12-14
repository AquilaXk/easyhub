import assert from 'node:assert/strict';
import test from 'node:test';
import {
  createSuggestionController,
  NEXT_MESSAGE_PROMPT,
  SUGGESTION_REASONING_EFFORT,
  SUGGESTION_TIMEOUT_MS,
  usableSuggestion,
} from './next-message-suggestion.ts';

function harness() {
  const calls = [];
  const pending = [];
  const shown = [];
  const controller = createSuggestionController(
    (request) => {
      calls.push(request);
      return new Promise((resolve, reject) => pending.push({ resolve, reject }));
    },
    (text) => shown.push(text)
  );
  return { controller, calls, pending, shown };
}

test('a suggestion is asked in the background and shown once it is one sendable line', async () => {
  const { controller, calls, pending, shown } = harness();
  const asked = controller.request('s1');
  assert.deepEqual(calls, [{ capability: 'askSide', sessionId: 's1', args: [NEXT_MESSAGE_PROMPT, true] }]);
  pending[0].resolve({ value: { text: ' "run the tests" ' } });
  await asked;
  assert.deepEqual(shown, ['run the tests']);
  assert.equal(controller.current(), 'run the tests');
});

test('a dropped guess shows nothing when its answer arrives, and cancels nothing on the runtime', async () => {
  const { controller, calls, pending, shown } = harness();
  const asked = controller.request('s1');
  controller.drop();
  pending[0].resolve({ value: { text: 'run the tests' } });
  await asked;
  assert.deepEqual(shown, []);
  assert.deepEqual(
    calls.map((call) => call.capability),
    ['askSide']
  );
});

test('a shown suggestion is cleared by a drop, and a failed guess shows nothing', async () => {
  const { controller, pending, shown } = harness();
  const first = controller.request('s1');
  pending[0].resolve({ text: 'commit this' });
  await first;
  controller.drop();
  assert.deepEqual(shown, ['commit this', '']);
  const second = controller.request('s1');
  pending[1].reject(new Error('Not asked'));
  await second;
  assert.deepEqual(shown, ['commit this', '']);
});

test('only one line a user would send is a suggestion', () => {
  assert.equal(usableSuggestion('  이제 커밋해줘  '), '이제 커밋해줘');
  assert.equal(usableSuggestion('“push it”'), 'push it');
  assert.equal(usableSuggestion(''), '');
  assert.equal(usableSuggestion('first\nsecond'), '');
  assert.equal(usableSuggestion('(no obvious next message)'), '');
  assert.equal(usableSuggestion('x'.repeat(101)), '');
});

test('cancelForTyping aborts an in-flight guess, cancels on the runtime, and ignores late replies', async () => {
  const { controller, calls, pending, shown } = harness();
  const asked = controller.request('s1');
  const signal = controller.signal();
  assert.ok(signal && !signal.aborted);

  controller.cancelForTyping();
  await Promise.resolve();
  assert.equal(signal.aborted, true);
  assert.equal(signal.reason, 'typing');
  assert.deepEqual(calls, [
    { capability: 'askSide', sessionId: 's1', args: [NEXT_MESSAGE_PROMPT, true] },
    { capability: 'cancelSide', sessionId: 's1', args: [{ backgroundOnly: true }] },
  ]);

  pending[0].resolve({ value: { text: 'late suggestion' } });
  await asked;
  assert.deepEqual(shown, []);

  // No-op when nothing is in flight: does not emit a spurious cancelSide.
  controller.cancelForTyping();
  await Promise.resolve();
  assert.equal(calls.length, 2);
});

test('an in-flight guess times out after 15s, aborts, cancels on the runtime, and drops late replies', async () => {
  const calls = [];
  const pending = [];
  const shown = [];
  const timers = new Map();
  let nextId = 1;
  const policies = [];
  const controller = createSuggestionController(
    (request) => {
      calls.push(request);
      return new Promise((resolve, reject) => pending.push({ resolve, reject }));
    },
    (text) => shown.push(text),
    {
      timeoutMs: 60_000, // Clamped fail-closed to SUGGESTION_TIMEOUT_MS (15_000).
      onRequestPolicy: (sessionId, policy, signal) => policies.push({ sessionId, policy, signal }),
      setTimeout: (fn, ms) => {
        const id = nextId++;
        timers.set(id, { fn, ms });
        return id;
      },
      clearTimeout: (id) => {
        timers.delete(id);
      },
    }
  );

  assert.deepEqual(controller.policy(), {
    timeoutMs: SUGGESTION_TIMEOUT_MS,
    reasoningEffort: SUGGESTION_REASONING_EFFORT,
  });
  assert.equal(SUGGESTION_TIMEOUT_MS, 15_000);
  assert.equal(SUGGESTION_REASONING_EFFORT, 'low');

  const asked = controller.request('s-timeout');
  assert.equal(policies.length, 1);
  assert.equal(policies[0].sessionId, 's-timeout');
  assert.equal(policies[0].policy.reasoningEffort, 'low');
  assert.equal(timers.size, 1);
  const [{ fn, ms }] = timers.values();
  assert.equal(ms, 15_000);

  fn();
  await Promise.resolve();
  assert.equal(policies[0].signal.aborted, true);
  assert.equal(policies[0].signal.reason, 'timeout');
  assert.deepEqual(calls, [
    { capability: 'askSide', sessionId: 's-timeout', args: [NEXT_MESSAGE_PROMPT, true] },
    { capability: 'cancelSide', sessionId: 's-timeout', args: [{ backgroundOnly: true }] },
  ]);

  pending[0].resolve({ value: { text: 'too late' } });
  await asked;
  assert.deepEqual(shown, []);
});

test('a synchronous invoke throw cleans up the 15s timeout timer and never dispatches cancelSide', async () => {
  const calls = [];
  const timers = new Map();
  let nextId = 1;
  const controller = createSuggestionController(
    (request) => {
      calls.push(request);
      throw new Error('bridge unavailable');
    },
    () => {},
    {
      setTimeout: (fn, ms) => {
        const id = nextId++;
        timers.set(id, { fn, ms });
        return id;
      },
      clearTimeout: (id) => {
        timers.delete(id);
      },
    }
  );

  await controller.request('s-sync-err');
  assert.equal(timers.size, 0, 'timeout timer must be cleared immediately on sync throw');
  assert.equal(controller.signal(), null, 'in-flight state must be cleared on sync throw');
  assert.deepEqual(calls, [{ capability: 'askSide', sessionId: 's-sync-err', args: [NEXT_MESSAGE_PROMPT, true] }]);
});
