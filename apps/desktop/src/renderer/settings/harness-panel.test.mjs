import assert from 'node:assert/strict';
import test from 'node:test';
import React, { act } from 'react';
import { installTestDom } from '../test-support/test-dom.mjs';
import {
  buildHarnessPromptPreview,
  DEFAULT_HARNESS_CONFIG,
  getHarnessConfig,
  HARNESS_STORAGE_KEY,
  matchesModelPattern,
  matchingModelsForRule,
  normalizeHarnessConfig,
  reorderList,
  saveHarnessConfig,
} from './harness-config-store.ts';
import { HarnessPanel } from './harness-panel.tsx';

test('harness config normalizes, reorders rules, matches models, and builds live prompt preview', () => {
  const reordered = reorderList(['a', 'b', 'c'], 0, 2);
  assert.deepEqual(reordered, ['b', 'c', 'a']);

  assert.equal(matchesModelPattern('claude-sonnet-4-5', 'claude-*'), true);
  assert.equal(matchesModelPattern('gpt-5.4', 'claude-*'), false);
  assert.equal(matchesModelPattern('gemini-2.5-pro', '*pro'), true);

  const models = [
    { provider: 'anthropic', model: 'claude-sonnet-4-5', display: 'Claude Sonnet 4.5' },
    { provider: 'openai', model: 'gpt-5.4', display: 'GPT-5.4' },
  ];
  const matched = matchingModelsForRule({ provider: 'anthropic', modelPattern: 'claude-*' }, models);
  assert.equal(matched.length, 1);
  assert.equal(matched[0].model, 'claude-sonnet-4-5');

  const config = normalizeHarnessConfig({
    ...DEFAULT_HARNESS_CONFIG,
    responseLanguage: 'ko',
    outputStyle: 'technical',
    delegationMode: 'swarm',
    backgroundCompaction: false,
    conditionalRules: [
      {
        id: 'c1',
        title: 'Anthropic concise',
        provider: 'anthropic',
        modelPattern: 'claude-*',
        role: 'lead',
        language: 'ko',
        instruction: 'Use bullet points for diffs.',
        enabled: true,
      },
    ],
  });
  const preview = buildHarnessPromptPreview(config, {
    role: 'lead',
    provider: 'anthropic',
    model: 'claude-sonnet-4-5',
  });
  assert.match(preview, /Always reply in: ko/);
  assert.match(preview, /Output style: technical/);
  assert.match(preview, /Delegation mode: swarm/);
  assert.match(preview, /Anthropic concise/);
  assert.match(preview, /Use bullet points for diffs/);
});

test('HarnessPanel persists edits locally and updates live preview', async (t) => {
  const { root, document, window } = installTestDom(t, { rootId: 'root', expose: ['HTMLElement'] });
  window.localStorage.removeItem(HARNESS_STORAGE_KEY);
  const calls = [];
  const context = {
    api: {
      invokeCapability: async (req) => {
        calls.push(req);
        return { value: true };
      },
    },
    data: {
      models: [{ provider: 'openai', model: 'gpt-5.4', display: 'GPT-5.4', effortOptions: [] }],
    },
    snapshot: null,
    pending: '',
    run: async () => undefined,
    refreshExtensions: async () => undefined,
    route: async () => undefined,
    setFast: async () => undefined,
    confirm: () => undefined,
    notice: () => undefined,
    updaterState: { status: 'disabled' },
    checkDesktopUpdate: async () => undefined,
    installDesktopUpdate: async () => undefined,
  };

  await act(async () => {
    root.render(React.createElement(HarnessPanel, context));
  });

  const previewBefore = document.querySelector('[data-harness-preview]').textContent;
  assert.match(previewBefore, /System Rules/);

  // Add a conditional rule and verify matching-model preview renders.
  const addCondBtn = [...document.querySelectorAll('button')].find((b) =>
    b.textContent.includes('Add conditional rule')
  );
  assert.ok(addCondBtn);
  await act(async () => {
    addCondBtn.click();
  });

  const matching = document.querySelector('[data-matching-count]');
  assert.equal(matching.getAttribute('data-matching-count'), '1');
  assert.equal(getHarnessConfig().conditionalRules.length, 1);

  // Reset cleanly.
  await act(async () => {
    saveHarnessConfig(DEFAULT_HARNESS_CONFIG);
  });
  assert.ok(calls.length >= 1);
});
