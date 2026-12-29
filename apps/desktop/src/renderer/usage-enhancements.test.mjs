import assert from 'node:assert/strict';
import test from 'node:test';
import React, { act } from 'react';
import { installTestDom } from './test-support/test-dom.mjs';
import { expandableAccounts } from './usage-account-pools.ts';
import {
  applySharedProviderOrder,
  clearHiddenUsageProviders,
  getHiddenUsageProviders,
  reorderSharedProviderOrder,
  setUsageProviderHidden,
} from './usage-provider-order.ts';
import { formatMeasuredContextDetail } from './context-usage.ts';
import { modelManagementProviders, providerCountLabel } from './settings/model-management-panel.tsx';
import { UsageStatsBody } from './UsageStatsSurface.tsx';
import { ActivityRailNavigation } from './activity-rail-navigation.tsx';
import { DEFAULT_ACTIVITY_RAIL_PINS } from '../shared/activity-rail-pins';

test('expandableAccounts always lists the active selected account first', () => {
  const ordered = expandableAccounts({
    selectedId: 'acc-2',
    accounts: [
      { id: 'acc-1', label: 'Personal', email: 'a@example.com', blockedUntil: null, limited: false, windows: [] },
      { id: 'acc-2', label: 'Work', email: 'b@example.com', blockedUntil: null, limited: false, windows: [] },
      { id: 'acc-3', label: 'Backup', email: 'c@example.com', blockedUntil: null, limited: false, windows: [] },
    ],
  });
  assert.deepEqual(
    ordered.map((entry) => entry.id),
    ['acc-2', 'acc-1', 'acc-3']
  );
});

test('usage provider preferences persist hidden limits and shared drag-to-reorder order', (t) => {
  installTestDom(t, { rootId: 'root' });
  clearHiddenUsageProviders();
  setUsageProviderHidden('codex', true);
  assert.deepEqual(getHiddenUsageProviders(), ['codex']);
  clearHiddenUsageProviders();
  assert.deepEqual(getHiddenUsageProviders(), []);

  const reordered = reorderSharedProviderOrder(
    ['claude-oauth', 'codex-oauth', 'gemini-oauth'],
    'gemini-oauth',
    'claude-oauth',
    'before'
  );
  assert.deepEqual(reordered, ['gemini-oauth', 'claude-oauth', 'codex-oauth']);
  assert.deepEqual(applySharedProviderOrder(['claude-oauth', 'codex-oauth', 'gemini-oauth', 'openai'], reordered), [
    'gemini-oauth',
    'claude-oauth',
    'codex-oauth',
    'openai',
  ]);
});

test('measured context detail fills without approximate tilde prefix', () => {
  const detail = formatMeasuredContextDetail(64_000, 200_000);
  assert.equal(detail, '64K / 200K (32%)');
  assert.equal(detail.includes('~'), false);
});

test('Model management shows loading/failed state instead of 0 and exposes ACP models', () => {
  assert.equal(
    providerCountLabel({ loading: true, unloaded: false, catalogError: null, shown: 0, models: [] }),
    'Loading…'
  );
  assert.equal(
    providerCountLabel({ loading: false, unloaded: true, catalogError: null, shown: 0, models: [] }),
    'Failed to load'
  );
  assert.equal(
    providerCountLabel({ loading: false, unloaded: false, catalogError: new Error('401'), shown: 0, models: [] }),
    'Failed to load'
  );

  const providers = modelManagementProviders({
    providerSetup: { api: [], oauth: [], local: [] },
    models: [
      {
        provider: 'acp-agent',
        model: 'acp-fast',
        display: 'ACP Fast',
        runner: 'acp',
        favorite: true,
        effortOptions: [],
      },
    ],
  });
  assert.equal(providers.length, 1);
  assert.equal(providers[0].id, 'acp-agent');
  assert.equal(providers[0].kind, 'ACP');
  assert.equal(providers[0].models[0].saved.favorite, true);
});

test('UsageStatsBody uses API value label and renders local conversation and agent breakdowns', async (t) => {
  const { root, document } = installTestDom(t, { rootId: 'root', expose: ['HTMLElement'] });
  await act(async () => {
    root.render(
      React.createElement(UsageStatsBody, {
        request: async () => ({}),
        data: {
          getUsageStats: {
            generatedAt: Date.now(),
            period: { fromMs: Date.now() - 3_600_000, toMs: Date.now() },
            totals: { tokens: 12000, turns: 3, input: 8000, output: 4000, cacheRead: 0, cacheWrite: 0 },
            providers: [
              {
                provider: 'claude-oauth',
                providerKind: 'oauth',
                tokens: 12000,
                turns: 3,
                costUsd: 0.42,
                share: 1,
                models: [],
              },
            ],
            conversations: [{ id: 's-1', title: 'Refactor shell', turns: 2, tokens: 8000, costUsd: 0.28 }],
            agents: [{ id: 'lead', name: 'Lead', turns: 3, tokens: 12000, costUsd: 0.42 }],
          },
        },
      })
    );
  });

  const text = document.body.textContent;
  assert.ok(text.includes('API value'));
  assert.ok(text.includes('Local breakdown'));
  assert.ok(text.includes('Refactor shell'));

  const byAgentTab = [...document.querySelectorAll('[role="tab"]')].find((el) => el.textContent.includes('By agent'));
  assert.ok(byAgentTab);
  await act(async () => {
    byAgentTab.click();
  });
  assert.ok(document.body.textContent.includes('Lead'));
});

test('ActivityRailNavigation supports dragging pins onto More and resetting to default layout', async (t) => {
  const { root, document, window } = installTestDom(t, { rootId: 'root', expose: ['HTMLElement'] });
  window.localStorage.setItem('easyhub.desktop.activity-rail-pins.v1', JSON.stringify(['sessions', 'projects']));
  const entries = DEFAULT_ACTIVITY_RAIL_PINS.map((id) => ({
    id,
    label: id,
    icon: () => null,
  }));

  await act(async () => {
    root.render(
      React.createElement(ActivityRailNavigation, {
        entries,
        activeId: 'sessions',
        onSelect: () => undefined,
      })
    );
  });

  const moreBtn = document.querySelector('[data-activity-more]');
  assert.ok(moreBtn);
  await act(async () => {
    const dropEvent = new window.Event('drop', { bubbles: true, cancelable: true });
    Object.defineProperty(dropEvent, 'dataTransfer', {
      value: {
        types: ['application/x-easyhub-activity-rail-pin'],
        getData: (type) => (type === 'application/x-easyhub-activity-rail-pin' ? 'projects' : ''),
      },
    });
    moreBtn.dispatchEvent(dropEvent);
  });
  assert.deepEqual(JSON.parse(window.localStorage.getItem('easyhub.desktop.activity-rail-pins.v1')), ['sessions']);

  await act(async () => {
    moreBtn.click();
  });
  const resetItem = [...document.querySelectorAll('button, [role="menuitem"]')].find((el) =>
    el.textContent.includes('Reset to default layout')
  );
  assert.ok(resetItem);
  await act(async () => {
    resetItem.click();
  });
  assert.deepEqual(
    JSON.parse(window.localStorage.getItem('easyhub.desktop.activity-rail-pins.v1')),
    DEFAULT_ACTIVITY_RAIL_PINS
  );
});
