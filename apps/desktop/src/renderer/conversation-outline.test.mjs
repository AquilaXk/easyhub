import assert from 'node:assert/strict';
import test from 'node:test';
import React, { act } from 'react';
import { installTestDom } from './test-support/test-dom.mjs';

const { dom } = installTestDom(null, {
  html: '<!doctype html><div id="root"></div>',
  jsdom: { url: 'https://easyhub.test/' },
  expose: ['HTMLElement', 'HTMLButtonElement', 'HTMLDivElement', 'Element', 'Node'],
  actEnvironment: false,
});
Object.defineProperty(globalThis, 'navigator', { configurable: true, value: dom.window.navigator });
globalThis.IS_REACT_ACT_ENVIRONMENT = true;

const { createRoot } = await import('react-dom/client');
const {
  activeOutlineTickIndex,
  buildConversationOutline,
  MAX_OUTLINE_PREVIEW_CHARS,
  MAX_OUTLINE_TICKS,
  MIN_OUTLINE_TURNS,
} = await import('./conversation-outline-model.ts');
const { ConversationOutline } = await import('./ConversationOutline.tsx');

function makeRows(turnCount) {
  const rows = [];
  for (let i = 1; i <= turnCount; i += 1) {
    if (i > 1) rows.push({ _tag: 'TurnGap', key: `gap:${i}`, turnKey: `turn:${i}` });
    rows.push({
      _tag: 'UserMessage',
      key: `u:${i}`,
      turnKey: `turn:${i}`,
      item: { id: `u-${i}`, kind: 'user', text: `Turn ${i}: inspect module ${i}` },
      attachedUser: false,
    });
    rows.push({
      _tag: 'AssistantPart',
      key: `a:${i}`,
      turnKey: `turn:${i}`,
      item: { id: `a-${i}`, kind: 'assistant', text: `Reply ${i}` },
    });
  }
  return rows;
}

test('buildConversationOutline auto-hides short conversations and caps long ones at 24 ticks', () => {
  assert.deepEqual(buildConversationOutline(makeRows(0)), []);
  assert.deepEqual(buildConversationOutline(makeRows(MIN_OUTLINE_TURNS - 1)), []);

  const exact = buildConversationOutline(makeRows(MIN_OUTLINE_TURNS));
  assert.equal(exact.length, MIN_OUTLINE_TURNS);
  assert.equal(exact[0].turnNumber, 1);
  assert.equal(exact.at(-1).turnNumber, MIN_OUTLINE_TURNS);

  const sampled = buildConversationOutline(makeRows(60));
  assert.equal(sampled.length, MAX_OUTLINE_TICKS);
  assert.equal(sampled[0].turnNumber, 1, 'always preserves first turn');
  assert.equal(sampled.at(-1).turnNumber, 60, 'always preserves last turn');
  assert.equal(sampled[0].totalTurns, 60);

  // Long user messages are truncated safely.
  const longRows = makeRows(5);
  longRows[0].item.text = 'X'.repeat(200);
  const longTicks = buildConversationOutline(longRows);
  assert.ok(longTicks[0].preview.length <= MAX_OUTLINE_PREVIEW_CHARS);
  assert.ok(longTicks[0].preview.endsWith('…'));

  // Binary search finds the covering tick cleanly.
  assert.equal(activeOutlineTickIndex(sampled, 0), 0);
  assert.equal(activeOutlineTickIndex(sampled, sampled[10].rowIndex + 1), 10);
  assert.equal(activeOutlineTickIndex(sampled, 9999), sampled.length - 1);
});

test('ConversationOutline renders, jumps on click, supports roving keyboard navigation, and cleans up scroll listeners', async () => {
  const host = dom.window.document.createElement('div');
  const viewportEl = dom.window.document.createElement('div');
  dom.window.document.body.append(host, viewportEl);
  Object.defineProperty(viewportEl, 'scrollHeight', { configurable: true, value: 4000 });
  Object.defineProperty(viewportEl, 'clientHeight', { configurable: true, value: 500 });
  let scrollTop = 0;
  Object.defineProperty(viewportEl, 'scrollTop', {
    configurable: true,
    get: () => scrollTop,
    set: (v) => {
      scrollTop = v;
    },
  });

  const frames = [];
  const origRaf = dom.window.requestAnimationFrame;
  const origCaf = dom.window.cancelAnimationFrame;
  dom.window.requestAnimationFrame = (cb) => {
    frames.push(cb);
    return frames.length;
  };
  dom.window.cancelAnimationFrame = () => {};

  const root = createRoot(host);
  const jumped = [];
  const viewport = { current: viewportEl };
  try {
    // Hidden on short conversations.
    await act(async () =>
      root.render(
        React.createElement(ConversationOutline, {
          rows: makeRows(2),
          viewport,
          onJumpToRow: (idx) => jumped.push(idx),
        })
      )
    );
    assert.equal(host.querySelector('.conversation-outline'), null);

    // Visible and capped at 24 ticks for 48 turns.
    const rows = makeRows(48);
    await act(async () =>
      root.render(
        React.createElement(ConversationOutline, {
          rows,
          viewport,
          onJumpToRow: (idx) => jumped.push(idx),
        })
      )
    );
    const nav = host.querySelector('nav.conversation-outline');
    assert.ok(nav);
    assert.equal(nav.getAttribute('aria-label'), 'Conversation outline');
    const ticks = [...host.querySelectorAll('.conversation-outline-tick')];
    assert.equal(ticks.length, 24);

    // Click tick #5 jumps to its rowIndex and updates aria-current.
    await act(async () => {
      ticks[5].dispatchEvent(new dom.window.MouseEvent('click', { bubbles: true }));
    });
    assert.equal(jumped.length, 1);
    assert.equal(ticks[5].getAttribute('aria-current'), 'location');

    // Keyboard roving navigation opens preview popover and Escape dismisses it.
    await act(async () => {
      ticks[5].focus();
      ticks[5].dispatchEvent(new dom.window.KeyboardEvent('keydown', { key: 'ArrowDown', bubbles: true }));
    });
    assert.equal(dom.window.document.activeElement, ticks[6]);
    const popover = host.querySelector('.conversation-outline-popover');
    assert.ok(popover?.textContent.includes('of 48'));

    await act(async () => {
      ticks[6].dispatchEvent(new dom.window.KeyboardEvent('keydown', { key: 'End', bubbles: true }));
    });
    assert.equal(dom.window.document.activeElement, ticks[23]);

    await act(async () => {
      ticks[23].dispatchEvent(new dom.window.KeyboardEvent('keydown', { key: 'Escape', bubbles: true }));
    });
    assert.equal(host.querySelector('.conversation-outline-popover'), null);

    // Scrolling updates active tick via rAF.
    scrollTop = 3500;
    await act(async () => {
      viewportEl.dispatchEvent(new dom.window.Event('scroll'));
      while (frames.length) frames.shift()(16);
    });
    assert.equal(ticks[23].getAttribute('aria-current'), 'location');

    // Switching to another 48-turn conversation (same 24 tick count) resyncs active tick from scrollTop.
    scrollTop = 0;
    const otherRows = makeRows(48).map((row) => ({ ...row, key: `other-${row.key}` }));
    await act(async () =>
      root.render(
        React.createElement(ConversationOutline, {
          rows: otherRows,
          viewport,
          onJumpToRow: (idx) => jumped.push(idx),
        })
      )
    );
    const otherTicks = [...host.querySelectorAll('.conversation-outline-tick')];
    assert.equal(otherTicks[0].getAttribute('aria-current'), 'location');
  } finally {
    await act(async () => root.unmount());
    host.remove();
    viewportEl.remove();
    dom.window.requestAnimationFrame = origRaf;
    dom.window.cancelAnimationFrame = origCaf;
  }
});

test('useTranscriptHandles scrollToRowRef uses synchronous auto scroll so follow cannot re-arm from bottom', async () => {
  const { useTranscriptHandles } = await import('./transcript-list-handles.ts');
  const calls = [];
  const scrollToRowRef = { current: () => {} };
  const scrollToEndRef = { current: () => {} };
  const virtualizerRef = {
    current: {
      options: { count: 20, anchorTo: 'start', followOnAppend: false, scrollEndThreshold: 12 },
      scrollToIndex: (index, options) => calls.push({ index, options }),
      setOptions() {},
    },
  };
  let cancelled = 0;
  let settled = 0;
  function Probe() {
    useTranscriptHandles({
      endPin: { request() {}, cancel() { cancelled += 1; } },
      scrollToEndRef,
      scrollToRowRef,
      virtualizerRef,
      anchorOverride: { current: null },
      settleHeldShrinks() { settled += 1; },
    });
    return null;
  }
  const host = dom.window.document.createElement('div');
  dom.window.document.body.appendChild(host);
  const root = createRoot(host);
  try {
    await act(async () => root.render(React.createElement(Probe)));
    scrollToRowRef.current(7);
    assert.equal(cancelled, 1);
    assert.equal(settled, 1);
    assert.deepEqual(calls, [{ index: 7, options: { align: 'start', behavior: 'auto' } }]);
  } finally {
    await act(async () => root.unmount());
    host.remove();
  }
});
