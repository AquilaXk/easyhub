import assert from 'node:assert/strict';
import test from 'node:test';
import React, { act } from 'react';
import { createRoot } from 'react-dom/client';
import { installTestDom } from './test-support/test-dom.mjs';

const { dom } = installTestDom(null, {
  html: '<!doctype html><html><body><div id="root"></div></body></html>',
  jsdom: { url: 'https://easyhub.test/', pretendToBeVisual: true },
  expose: [
    'HTMLElement',
    'HTMLButtonElement',
    'HTMLInputElement',
    'HTMLTextAreaElement',
    'HTMLDivElement',
    'Element',
    'Node',
    'Range',
    'NodeFilter',
  ],
  actEnvironment: false,
});
Object.defineProperty(globalThis, 'navigator', { configurable: true, value: dom.window.navigator });
globalThis.IS_REACT_ACT_ENVIRONMENT = true;

const { DEFAULT_REPLY_STYLE, getReplyStyle, projectReplyStyleRows, setReplyStyle } = await import(
  './transcript-reply-style-preference.ts'
);
const { clearSessionReasoning, extractItemReasoning, rememberTurnReasoning, resolveRowReasoning } = await import(
  './transcript-reasoning-store.ts'
);
const { TranscriptReasoningDisclosure, reasoningSummaryLabel } = await import('./transcript-reasoning.tsx');
const { firstChangedRowIndex, installIncrementalMeasurementRebuild, rebuildFlatOffsetsIncremental } = await import(
  './transcript-list-incremental.ts'
);
const {
  centerSearchMatchInViewport,
  computeCenteredMatchScrollTop,
  findTranscriptMatches,
  isTranscriptFindShortcut,
  reduceTranscriptSearch,
} = await import('./transcript-search.ts');
const { TranscriptFindBar } = await import('./TranscriptFindBar.tsx');
const { adjacentPromptRowIndex, isPromptRailNavigationShortcut } = await import('./conversation-outline-model.ts');
const { isConversationOutlineEnabled, setConversationOutlineEnabled } = await import(
  './conversation-outline-preference.ts'
);
const { ConversationOutline } = await import('./ConversationOutline.tsx');
const {
  collectTurnReplyText,
  collectTurnReplyTextFromItems,
  stripMarkdownFormatting,
  TranscriptMessageActionsContext,
} = await import('./transcript-message-actions.ts');
const { TranscriptResponseFooter, TranscriptRow } = await import('./transcript-row.tsx');
const { MarkdownSessionContext } = await import('./MarkdownLink.tsx');
const { replyQuotesFor, resetReplyQuotes } = await import('./reply-quotes.ts');
const { promptRestoreRecord } = await import('./steer-actions.ts');
const { restoreAttachmentsFromRecord } = await import('./composer-attachment-restore.ts');
const { HIDDEN_WORKER_RECLAIM_MS, VISIBLE_WORKER_IDLE_MS } = await import('./markdown-worker-client.ts');
const { captureAnchorViewportY, restoreAnchorViewportY } = await import('./transcript-tool/disclosure.ts');

function makeTurnRows() {
  return [
    {
      _tag: 'UserMessage',
      key: 's:u1',
      turnKey: 'turn:1',
      item: { id: 'u1', kind: 'user', text: 'Investigate search bug', at: 1_700_000_000_000 },
      attachedUser: false,
    },
    {
      _tag: 'ToolActivity',
      key: 's:t1:tool-activity',
      turnKey: 'turn:1',
      items: [{ id: 't1', kind: 'tool', name: 'read', args: { path: 'a.ts' }, result: 'ok', completedAt: 10 }],
    },
    {
      _tag: 'AssistantPart',
      key: 's:a1',
      turnKey: 'turn:1',
      item: {
        id: 'a1',
        kind: 'assistant',
        text: 'First block finding.',
        reasoning: 'Checked index alignment and virtualizer cache.',
        reasoningDurationMs: 12_000,
      },
    },
    {
      _tag: 'ToolActivity',
      key: 's:t2:tool-activity',
      turnKey: 'turn:1',
      open: true,
      items: [{ id: 't2', kind: 'tool', name: 'edit', args: { path: 'a.ts' }, result: 'patched', completedAt: 20 }],
    },
    {
      _tag: 'AssistantPart',
      key: 's:a2',
      turnKey: 'turn:1',
      item: {
        id: 'a2',
        kind: 'assistant',
        text: '## Final fix\n\nUpdated **search** in `src/search.ts`.\n\n```ts\nconst needle = "token";\n```',
        at: 1_700_000_010_000,
      },
      completion: { kind: 'turndone', status: 'complete', elapsedMs: 15_000, checkpointId: 'cp-1' },
    },
  ];
}

test('replyStyle defaults to full, persists concise, and collapses work-lines above newest text block in concise mode', () => {
  window.localStorage.clear();
  assert.equal(DEFAULT_REPLY_STYLE, 'full');
  assert.equal(getReplyStyle(), 'full');

  const rows = makeTurnRows();
  assert.equal(projectReplyStyleRows(rows, 'full'), rows, 'full mode returns exact row array identity');

  setReplyStyle('concise');
  assert.equal(getReplyStyle(), 'concise');

  const concise = projectReplyStyleRows(rows, 'concise');
  const toolRows = concise.filter((r) => r._tag === 'ToolActivity');
  assert.equal(toolRows.length, 1, 'concise mode merges turn work-lines into a single group');
  assert.equal(toolRows[0].items.length, 2, 'merged group preserves all tool calls in order');
  assert.equal(toolRows[0].open, true, 'merged group preserves live running open state');

  const mergedIdx = concise.findIndex((r) => r._tag === 'ToolActivity');
  const newestAssistantIdx = concise.findIndex((r) => r.key === 's:a2');
  assert.equal(mergedIdx, newestAssistantIdx - 1, 'single work-line sits immediately above newest text block');

  setReplyStyle('full');
  assert.equal(getReplyStyle(), 'full');
});

test('reasoning persists across stops/failures/reloads, collapses/expands with anchor preservation, and auto-expands on search match', async () => {
  clearSessionReasoning();
  const extracted = extractItemReasoning(
    { id: 'a1', kind: 'assistant', text: 'Done', reasoning: 'Verified edge cases.', reasoningDurationMs: 8_000 },
    undefined
  );
  assert.deepEqual(extracted, { text: 'Verified edge cases.', durationMs: 8_000, streaming: false });
  assert.equal(reasoningSummaryLabel(extracted), 'Thought for 8s');

  // Persist reasoning from a live turn, then resolve after a failure/reload where item omits reasoning.
  rememberTurnReasoning('sess-r', 'turn:t-fail', { text: 'Investigated flaky timer before stop.', durationMs: 6_000 });
  const recovered = resolveRowReasoning(
    'sess-r',
    { id: 'err-1', kind: 'turndone', status: 'failed' },
    { rowKey: 'sess-r:failed:t-fail', turnKey: 't-fail', allowTurnFallback: true }
  );
  assert.equal(recovered?.text, 'Investigated flaky timer before stop.');
  assert.equal(recovered?.durationMs, 6_000);

  // Render TranscriptReasoningDisclosure: collapsed by default, toggles open on click, auto-expands on search match.
  const host = dom.window.document.createElement('div');
  host.className = 'transcript';
  dom.window.document.body.append(host);
  const root = createRoot(host);
  try {
    await act(async () => {
      root.render(React.createElement(TranscriptReasoningDisclosure, { reasoning: extracted }));
    });
    const toggle = host.querySelector('.transcript-reasoning-toggle');
    assert.ok(toggle);
    assert.equal(toggle.getAttribute('aria-expanded'), 'false');
    assert.equal(host.querySelector('.transcript-reasoning-body'), null);

    await act(async () => {
      toggle.click();
    });
    assert.equal(toggle.getAttribute('aria-expanded'), 'true');
    assert.ok(host.querySelector('.transcript-reasoning-body')?.textContent.includes('Verified edge cases.'));

    // Re-render collapsed then trigger search auto-expand.
    await act(async () => {
      root.render(
        React.createElement(TranscriptReasoningDisclosure, {
          key: 'search-case',
          reasoning: extracted,
          searchExpanded: true,
          searchQuery: 'edge cases',
        })
      );
    });
    const mark = host.querySelector('mark.transcript-search-highlight');
    assert.ok(mark, 'matched reasoning text is highlighted');
    assert.equal(mark.textContent, 'edge cases');
    assert.equal(host.querySelector('.transcript-reasoning')?.getAttribute('data-search-expanded'), 'true');
  } finally {
    await act(async () => root.unmount());
    host.remove();
    clearSessionReasoning();
  }
});

test('captureAnchorViewportY and restoreAnchorViewportY keep clicked disclosure header steady (zero visual jump)', () => {
  const scroller = dom.window.document.createElement('div');
  scroller.className = 'transcript';
  const button = dom.window.document.createElement('button');
  scroller.append(button);
  dom.window.document.body.append(scroller);
  Object.defineProperty(scroller, 'scrollHeight', { configurable: true, value: 2000 });
  Object.defineProperty(scroller, 'clientHeight', { configurable: true, value: 600 });
  let top = 400;
  Object.defineProperty(scroller, 'scrollTop', {
    configurable: true,
    get: () => top,
    set: (v) => {
      top = v;
    },
  });
  let rectTop = 220;
  button.getBoundingClientRect = () => ({
    top: rectTop,
    bottom: rectTop + 28,
    left: 0,
    right: 200,
    width: 200,
    height: 28,
  });
  try {
    const snap = captureAnchorViewportY(button);
    assert.ok(snap);
    // Simulate layout shift of +45px after expansion above or re-layout.
    rectTop = 265;
    const delta = restoreAnchorViewportY(snap);
    assert.equal(delta, 45);
    assert.equal(scroller.scrollTop, 445);
  } finally {
    scroller.remove();
  }
});

test('incremental virtualizer offset rebuild recomputes ONLY from the first changed row', () => {
  const prevRows = Array.from({ length: 200 }, (_, i) => ({ key: `row:${i}` }));
  const appendedRows = [...prevRows, { key: 'row:200' }];
  assert.equal(firstChangedRowIndex(prevRows, prevRows), 200);
  assert.equal(firstChangedRowIndex(prevRows, appendedRows), 200);

  const mutatedRows = prevRows.slice();
  mutatedRows[180] = { key: 'row:180-v2' };
  assert.equal(firstChangedRowIndex(prevRows, mutatedRows), 180);

  const calls = [];
  const initial = rebuildFlatOffsetsIncremental({
    previousFlat: null,
    previousCount: 0,
    count: 200,
    firstChangedIndex: 0,
    getSize: (i) => {
      calls.push(i);
      return 50;
    },
  });
  assert.equal(initial.rebuiltCount, 200);
  assert.equal(initial.totalSize, 10_000);

  calls.length = 0;
  const afterAppend = rebuildFlatOffsetsIncremental({
    previousFlat: initial.flat,
    previousCount: 200,
    count: 201,
    firstChangedIndex: 200,
    getSize: (i) => {
      calls.push(i);
      return 75;
    },
  });
  assert.deepEqual(calls, [200], 'append only queries size for the newly appended row');
  assert.equal(afterAppend.rebuiltCount, 1);
  assert.equal(afterAppend.flat[199 * 2], 9_950);
  assert.equal(afterAppend.flat[200 * 2], 10_000);
  assert.equal(afterAppend.totalSize, 10_075);

  // Verify installIncrementalMeasurementRebuild preserves pendingMin on append instead of resetting to null.
  let count = 200;
  let firstChanged = 200;
  const fakeCore = {
    pendingMin: null,
    _flatMeasurements: new Float64Array(400),
    getMeasurementOptions() {
      this.pendingMin = null;
      return {
        count,
        paddingStart: 0,
        scrollMargin: 0,
        getItemKey: (i) => `row:${i}`,
        enabled: true,
        lanes: 1,
        laneAssignmentMode: 'estimate',
        gap: 0,
      };
    },
  };
  installIncrementalMeasurementRebuild(fakeCore, () => firstChanged);
  fakeCore.getMeasurementOptions(); // initial snapshot
  count = 201;
  firstChanged = 200;
  fakeCore.getMeasurementOptions();
  assert.equal(fakeCore.pendingMin, 200, 'append sets pendingMin=200 instead of null (full O(N) rebuild)');
});

test('Ctrl+F / Cmd+F search matches loaded messages, code blocks, and folded reasoning, and centers active match vertically', async () => {
  assert.equal(isTranscriptFindShortcut({ key: 'f', ctrlKey: true }, false), true);
  assert.equal(isTranscriptFindShortcut({ key: 'f', metaKey: true }, true), true);
  assert.equal(isTranscriptFindShortcut({ key: 'f', metaKey: true }, false), false);
  assert.equal(isTranscriptFindShortcut({ key: 'f', ctrlKey: true, shiftKey: true }, false), false);

  const rows = makeTurnRows();
  // Match inside folded reasoning
  const reasoningMatches = findTranscriptMatches(rows, 'virtualizer cache');
  assert.equal(reasoningMatches.length, 1);
  assert.equal(reasoningMatches[0].source, 'reasoning');
  assert.equal(reasoningMatches[0].rowKey, 's:a1');

  // Match inside fenced code block
  const codeMatches = findTranscriptMatches(rows, 'const needle = "token"');
  assert.equal(codeMatches.length, 1);
  assert.equal(codeMatches[0].source, 'body');
  assert.equal(codeMatches[0].rowKey, 's:a2');

  // Reducer wraps cleanly across next/prev
  let state = reduceTranscriptSearch({ kind: 'closed' }, { type: 'open', initialQuery: 'search' });
  assert.equal(state.kind, 'open');
  state = reduceTranscriptSearch(state, { type: 'step', delta: -1, totalMatches: 3 });
  assert.equal(state.activeMatchIndex, 2);
  state = reduceTranscriptSearch(state, { type: 'step', delta: 1, totalMatches: 3 });
  assert.equal(state.activeMatchIndex, 0);

  // Vertical centering inside a long reply with bottom dock inset
  const centered = computeCenteredMatchScrollTop({
    currentScrollTop: 100,
    scrollHeight: 5000,
    clientHeight: 800,
    viewportTop: 0,
    matchTop: 1200,
    matchHeight: 20,
    bottomInset: 100,
  });
  // matchCenterInContent = 100 + 1200 + 10 = 1310; usableHeight = 700; target = 1310 - 350 = 960
  assert.equal(centered, 960);

  // centerSearchMatchInViewport locates text occurrence inside mounted row
  const viewport = dom.window.document.createElement('div');
  viewport.className = 'transcript';
  const rowEl = dom.window.document.createElement('div');
  rowEl.className = 'transcript-virtual-row';
  rowEl.dataset.index = '4';
  const body = dom.window.document.createElement('div');
  body.className = 'message-body';
  body.textContent = 'Intro text ... const needle = "token"; ... tail';
  rowEl.append(body);
  viewport.append(rowEl);
  dom.window.document.body.append(viewport);
  Object.defineProperty(viewport, 'scrollHeight', { configurable: true, value: 4000 });
  Object.defineProperty(viewport, 'clientHeight', { configurable: true, value: 600 });
  let scrollTop = 0;
  Object.defineProperty(viewport, 'scrollTop', {
    configurable: true,
    get: () => scrollTop,
    set: (v) => {
      scrollTop = v;
    },
  });
  viewport.getBoundingClientRect = () => ({ top: 0, bottom: 600, left: 0, right: 800, width: 800, height: 600 });
  rowEl.getBoundingClientRect = () => ({ top: 1500, bottom: 2500, left: 0, right: 800, width: 800, height: 1000 });
  body.getBoundingClientRect = () => ({ top: 1500, bottom: 2500, left: 0, right: 800, width: 800, height: 1000 });
  try {
    const ok = centerSearchMatchInViewport(viewport, codeMatches[0], 'const needle = "token"', false);
    assert.equal(ok, true);
    assert.ok(viewport.scrollTop > 0, 'viewport scrolled to center match');
  } finally {
    viewport.remove();
  }

  // TranscriptFindBar keyboard interactions: Enter, Shift+Enter, Escape
  const host = dom.window.document.createElement('div');
  dom.window.document.body.append(host);
  const root = createRoot(host);
  const events = [];
  try {
    await act(async () => {
      root.render(
        React.createElement(TranscriptFindBar, {
          open: true,
          query: 'search',
          caseSensitive: false,
          activeIndex: 1,
          totalMatches: 5,
          onQueryChange: (q) => events.push(['query', q]),
          onToggleCase: () => events.push(['case']),
          onNext: () => events.push(['next']),
          onPrev: () => events.push(['prev']),
          onClose: () => events.push(['close']),
        })
      );
    });
    assert.equal(host.querySelector('.transcript-find-count')?.textContent, '2 / 5');
    const input = host.querySelector('.transcript-find-input');
    assert.ok(input);
    await act(async () => {
      input.dispatchEvent(new dom.window.KeyboardEvent('keydown', { key: 'Enter', bubbles: true }));
      input.dispatchEvent(new dom.window.KeyboardEvent('keydown', { key: 'Enter', shiftKey: true, bubbles: true }));
      input.dispatchEvent(new dom.window.KeyboardEvent('keydown', { key: 'Escape', bubbles: true }));
    });
    assert.deepEqual(events, [['next'], ['prev'], ['close']]);
  } finally {
    await act(async () => root.unmount());
    host.remove();
  }
});

test('Prompt rail supports Alt+Up/Down & macOS Cmd+Option+Up/Down shortcuts and user visibility toggle', async () => {
  assert.equal(isPromptRailNavigationShortcut({ key: 'ArrowUp', altKey: true }, false), 'prev');
  assert.equal(isPromptRailNavigationShortcut({ key: 'ArrowDown', altKey: true }, false), 'next');
  assert.equal(isPromptRailNavigationShortcut({ key: 'ArrowUp', altKey: true, metaKey: true }, true), 'prev');
  assert.equal(isPromptRailNavigationShortcut({ key: 'ArrowUp', altKey: true, metaKey: true }, false), null);

  const rows = [];
  for (let i = 1; i <= 5; i += 1) {
    rows.push({
      _tag: 'UserMessage',
      key: `u:${i}`,
      turnKey: `t:${i}`,
      item: { id: `u${i}`, kind: 'user', text: `Prompt ${i}` },
      attachedUser: false,
    });
    rows.push({
      _tag: 'AssistantPart',
      key: `a:${i}`,
      turnKey: `t:${i}`,
      item: { id: `a${i}`, kind: 'assistant', text: `Answer ${i}` },
    });
  }
  assert.equal(adjacentPromptRowIndex(rows, 4, 'prev'), 2);
  assert.equal(adjacentPromptRowIndex(rows, 4, 'next'), 6);

  // Preference toggle hides visual rail while keeping Alt+Up/Down navigation active
  setConversationOutlineEnabled(false);
  assert.equal(isConversationOutlineEnabled(), false);

  const convo = dom.window.document.createElement('section');
  convo.className = 'conversation';
  const viewportEl = dom.window.document.createElement('div');
  Object.defineProperty(viewportEl, 'scrollHeight', { configurable: true, value: 1000 });
  Object.defineProperty(viewportEl, 'clientHeight', { configurable: true, value: 200 });
  Object.defineProperty(viewportEl, 'scrollTop', { configurable: true, value: 0 });
  const host = dom.window.document.createElement('div');
  convo.append(viewportEl, host);
  dom.window.document.body.append(convo);
  const root = createRoot(host);
  const jumped = [];
  try {
    await act(async () => {
      root.render(
        React.createElement(ConversationOutline, {
          rows,
          viewport: { current: viewportEl },
          onJumpToRow: (idx) => jumped.push(idx),
        })
      );
    });
    assert.equal(host.querySelector('.conversation-outline'), null, 'rail hidden when preference is disabled');

    await act(async () => {
      convo.dispatchEvent(new dom.window.KeyboardEvent('keydown', { key: 'ArrowDown', altKey: true, bubbles: true }));
    });
    assert.deepEqual(jumped, [2], 'Alt+ArrowDown jumps to next prompt even when visual rail is toggled off');

    await act(async () => {
      convo.dispatchEvent(new dom.window.KeyboardEvent('keydown', { key: 'ArrowUp', altKey: true, bubbles: true }));
    });
    assert.deepEqual(jumped, [2, 0], 'Alt+ArrowUp jumps back to previous prompt');
  } finally {
    await act(async () => root.unmount());
    convo.remove();
    setConversationOutlineEnabled(true);
  }
});

test('multi-block copy, plain copy, quote, optional Undo/Fork hooks, user timestamps, and returned prompt attachments work cleanly', async () => {
  const rows = makeTurnRows();
  const multiText = collectTurnReplyText(rows, 'turn:1', 'fallback');
  assert.ok(multiText.includes('First block finding.'));
  assert.ok(multiText.includes('## Final fix'));

  const fromItems = collectTurnReplyTextFromItems(
    [
      { id: 'u1', kind: 'user', text: 'hi' },
      { id: 'a1', kind: 'assistant', text: 'Block one' },
      { id: 't1', kind: 'tool', name: 'read' },
      { id: 'a2', kind: 'assistant', text: 'Block two' },
    ],
    ['t1', 't1', 't1', 't1'],
    't1',
    'Block two'
  );
  assert.equal(fromItems, 'Block one\n\nBlock two');

  const plain = stripMarkdownFormatting(
    '## Summary\n\nCheck **bold**, *italic*, [docs](https://example.com), and `code()`.\n\n```js\nconst x = 1;\n```'
  );
  assert.equal(plain, 'Summary\n\nCheck bold, italic, docs, and code().\n\nconst x = 1;');

  const writes = [];
  Object.defineProperty(navigator, 'clipboard', {
    configurable: true,
    value: {
      writeText: async (value) => {
        writes.push(value);
      },
    },
  });
  resetReplyQuotes();
  const undoCalls = [];
  const forkCalls = [];

  const host = dom.window.document.createElement('div');
  dom.window.document.body.append(host);
  const root = createRoot(host);
  try {
    await act(async () => {
      root.render(
        React.createElement(
          MarkdownSessionContext.Provider,
          { value: 'sess-actions' },
          React.createElement(
            TranscriptMessageActionsContext.Provider,
            {
              value: {
                onUndo: (payload) => undoCalls.push(payload),
                onForkFromHere: (payload) => forkCalls.push(payload),
              },
            },
            React.createElement(TranscriptResponseFooter, {
              item: { id: 'a2', kind: 'assistant', text: '**Final block**', at: 1_700_000_010_000 },
              completion: { kind: 'turndone', status: 'complete', elapsedMs: 2_000, checkpointId: 'cp-9' },
              fullReplyText: '## Intro\n\n**Final block**',
              turnKey: 'turn:9',
            })
          )
        )
      );
    });

    await act(async () => host.querySelector('.response-copy').click());
    await act(async () => host.querySelector('.response-copy-plain').click());
    await act(async () => host.querySelector('.response-quote').click());
    await act(async () => host.querySelector('.response-undo').click());
    await act(async () => host.querySelector('.response-fork').click());

    assert.deepEqual(writes, ['## Intro\n\n**Final block**', 'Intro\n\nFinal block']);
    assert.deepEqual(replyQuotesFor('sess-actions'), ['## Intro\n**Final block**']);
    assert.equal(undoCalls.length, 1);
    assert.equal(undoCalls[0].checkpointId, 'cp-9');
    assert.equal(forkCalls.length, 1);
    assert.equal(forkCalls[0].itemId, 'a2');

    // User message renders send timestamp beside action button
    await act(async () => {
      root.render(
        React.createElement(TranscriptRow, {
          item: { id: 'u-ts', kind: 'user', text: 'Hello timestamp', at: 1_700_000_010_000 },
        })
      );
    });
    assert.ok(host.querySelector('.message-user-meta .message-user-time')?.textContent.trim().length > 0);
    assert.ok(host.querySelector('.message-user-meta .message-user-copy'));
  } finally {
    await act(async () => root.unmount());
    host.remove();
    resetReplyQuotes();
  }

  // Returned-to-composer prompt keeps file attachments and filenames intact even without pre-inserted inline tokens.
  const record = promptRestoreRecord(
    [
      { type: 'text', text: 'Please summarize this report' },
      { type: 'file', filename: 'Q4 Report.pdf', mimeType: 'application/pdf', data: 'JVBERi0xLjQ=' },
    ],
    {}
  );
  const restored = restoreAttachmentsFromRecord(record, String(record.text || ''), {
    reservedIds: new Set(),
    sequence: { current: 1 },
  });
  assert.equal(restored.attachments.length, 1);
  assert.equal(restored.attachments[0].name, 'Q4 Report.pdf');
  assert.equal(restored.attachments[0].kind, 'pdf');
});

test('Markdown worker idle reclaim uses 60s visible and 15s hidden thresholds', () => {
  assert.equal(VISIBLE_WORKER_IDLE_MS, 60_000);
  assert.equal(HIDDEN_WORKER_RECLAIM_MS, 15_000);
});
