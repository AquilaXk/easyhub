import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import React, { act } from 'react';
import { createRoot } from 'react-dom/client';
import { renderToStaticMarkup } from 'react-dom/server';
import { installTestDom } from './test-support/test-dom.mjs';

import {
  DEFAULT_TRANSCRIPT_WIDTH,
  getTranscriptWidth,
  normalizeTranscriptWidth,
  setTranscriptWidth,
  subscribeTranscriptWidth,
} from './transcript-width-preference.ts';
import { resolveExternalSenderTag } from './transcript-primitives.tsx';
import { TranscriptRow } from './transcript-row.tsx';
import { TranscriptAssistantRow } from './TranscriptAssistantRow.tsx';
import { computeScrollAnchorAdjustment, detectPrependedPrefixCount } from './transcript-list-incremental.ts';
import { planLongReplyInitialDraw } from './markdown-block-parking.ts';
import { GeneralPanel } from './settings/general-panel.tsx';

test('transcript width preference normalizes, persists, and notifies subscribers', () => {
  const { restore } = installTestDom(null, { jsdom: { url: 'https://easyhub.test/' } });
  try {
    assert.equal(normalizeTranscriptWidth(undefined), DEFAULT_TRANSCRIPT_WIDTH);
    assert.equal(normalizeTranscriptWidth('invalid'), 'default');
    assert.equal(normalizeTranscriptWidth('wide'), 'wide');
    assert.equal(normalizeTranscriptWidth('full'), 'full');
    assert.equal(getTranscriptWidth(), 'default');

    let calls = 0;
    const unsubscribe = subscribeTranscriptWidth(() => {
      calls += 1;
    });
    assert.equal(setTranscriptWidth('wide'), true);
    assert.equal(getTranscriptWidth(), 'wide');
    assert.equal(calls, 1);

    assert.equal(setTranscriptWidth('full'), true);
    assert.equal(getTranscriptWidth(), 'full');
    assert.equal(calls, 2);

    unsubscribe();
    setTranscriptWidth('default');
    assert.equal(calls, 2);
  } finally {
    restore();
  }
});

test('Settings GeneralPanel exposes Conversation width selector (default / wide / full)', async () => {
  const { dom, restore } = installTestDom(null, { jsdom: { url: 'https://easyhub.test/' } });
  const container = dom.window.document.getElementById('root');
  const root = createRoot(container);
  try {
    setTranscriptWidth('default');
    await act(async () => {
      root.render(
        React.createElement(GeneralPanel, {
          api: {},
          data: { profile: { title: 'QA', language: 'system', languages: [], experienceLevels: [] } },
          pending: '',
          run: async () => undefined,
          confirm: () => {},
        })
      );
    });
    const combo = container.querySelector('[role="combobox"][aria-label="Conversation width"]');
    assert.ok(combo, 'Conversation width selector must render in Settings -> General');
    assert.match(combo.textContent, /Default/);

    await act(async () => {
      combo.click();
    });
    const options = [...dom.window.document.querySelectorAll('[role="option"]')].map((el) => el.textContent.trim());
    assert.deepEqual(options, ['Default', 'Wide', 'Full width']);

    const wideOption = [...dom.window.document.querySelectorAll('[role="option"]')].find(
      (el) => el.textContent.trim() === 'Wide'
    );
    await act(async () => {
      wideOption.click();
    });
    assert.equal(getTranscriptWidth(), 'wide');
  } finally {
    await act(async () => root.unmount());
    restore();
  }
});

test('sender tag badges render over messages sent by another session or bot while keeping direct user messages clean', () => {
  const crossSessionItem = {
    kind: 'user',
    id: 'u-session',
    text: 'Build finished cleanly.',
    sourceSessionTitle: 'CI Monitor',
  };
  assert.deepEqual(resolveExternalSenderTag(crossSessionItem), { label: 'CI Monitor', kind: 'session' });
  const sessionHtml = renderToStaticMarkup(React.createElement(TranscriptRow, { item: crossSessionItem }));
  assert.match(sessionHtml, /message-sender-tag/);
  assert.match(sessionHtml, /data-sender-kind="session"/);
  assert.match(sessionHtml, /CI Monitor/);

  const botAssistantItem = {
    kind: 'assistant',
    id: 'a-bot',
    text: 'Automated check complete.',
    fromAgentName: 'Security Bot',
  };
  assert.deepEqual(resolveExternalSenderTag(botAssistantItem), { label: 'Security Bot', kind: 'bot' });
  const assistantHtml = renderToStaticMarkup(
    React.createElement(TranscriptAssistantRow, { live: false, item: botAssistantItem })
  );
  assert.match(assistantHtml, /data-sender-kind="bot"/);
  assert.match(assistantHtml, /Security Bot/);

  const directUser = { kind: 'user', id: 'u-direct', text: 'Hello', sender: 'user' };
  assert.equal(resolveExternalSenderTag(directUser), null);
});

test('12-transcript.css styles conversation width variants, sender tag badges, and muted grey timestamps', () => {
  const css = readFileSync(new URL('./desktop/12-transcript.css', import.meta.url), 'utf8');
  assert.match(css, /\[data-conversation-width="wide"\]/);
  assert.match(css, /\[data-conversation-width="full"\]/);
  assert.match(css, /\.message-sender-tag\[data-sender-kind="bot"\]/);
  assert.match(css, /\.message-sender-tag\[data-sender-kind="session"\]/);
  assert.match(css, /\.message-time\s*\{[^}]*--mx-text-muted/s);
});

test('incremental prepend detection, scroll anchor adjustment, and bottom-first long-reply planning stay exact', () => {
  const before = [{ key: 'm1' }, { key: 'm2' }, { key: 'm3' }];
  const withPrependedDateHeader = [{ key: 'date:yesterday' }, { key: 'm0' }, ...before];
  assert.equal(detectPrependedPrefixCount(before, withPrependedDateHeader), 2);
  assert.equal(detectPrependedPrefixCount(before, [...before, { key: 'm4' }]), 0);

  // Reader scrolled away from bottom looking at m2 (offset 40px below viewport top).
  const adjusted = computeScrollAnchorAdjustment({
    anchorKey: 'm2',
    anchorOffsetBefore: 40,
    rowsAfter: withPrependedDateHeader,
    measurementsAfter: [
      { start: 0, size: 28 },
      { start: 28, size: 120 },
      { start: 148, size: 100 },
      { start: 248, size: 110 },
      { start: 358, size: 90 },
    ],
    previousScrollTop: 60,
    isAnchoredBottom: false,
  });
  // m2 moved from start=100 to start=248 -> nextScrollTop = 248 - 40 = 208 (+148px).
  assert.equal(adjusted.anchorIndexAfter, 3);
  assert.equal(adjusted.nextScrollTop, 208);
  assert.equal(adjusted.delta, 148);

  // Bottom-first initial draw for a 60-block long reply opens at the tail and defers earlier blocks.
  const plan = planLongReplyInitialDraw({ totalBlocks: 60, initialTailBlocks: 16, anchorBottom: true });
  assert.deepEqual(plan, { startIndex: 44, endIndex: 59, lazyEarlierCount: 44 });
});
