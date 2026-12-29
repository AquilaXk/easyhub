import assert from 'node:assert/strict';
import test from 'node:test';
import React, { act } from 'react';
import { installTestDom } from '../test-support/test-dom.mjs';
import { buildStorageDeletionPreview, defaultStorageCategories, formatStorageBytes } from './storage-model.ts';
import { StoragePanel } from './storage-panel.tsx';
import { CheckpointsSection } from './checkpoints-section.tsx';
import {
  getComposerLayoutPreferences,
  moveComposerLayoutChip,
  resetComposerLayoutSurface,
  toggleComposerLayoutChip,
} from './composer-layout-store.ts';

test('storage model formats bytes and explicitly flags irreversible items in deletion preview', () => {
  assert.equal(formatStorageBytes(512), '512 B');
  assert.equal(formatStorageBytes(1024 * 1024 * 2.5), '2.50 MB');

  const categories = defaultStorageCategories({
    caches: { bytes: 1024 * 500, count: 10 },
    checkpoints: { bytes: 1024 * 1024 * 4, count: 6 },
    media: { bytes: 0, count: 0 },
  });
  const cacheOnly = buildStorageDeletionPreview(categories, ['caches']);
  assert.equal(cacheOnly.hasIrreversible, false);
  assert.equal(cacheOnly.totalItems, 10);

  const allPreview = buildStorageDeletionPreview(categories);
  assert.equal(allPreview.hasIrreversible, true);
  assert.deepEqual(
    allPreview.irreversibleCategories.map((entry) => entry.id),
    ['checkpoints']
  );
});

test('StoragePanel marks irreversible items and asks confirmation before single and Clean-up-all deletions', async (t) => {
  const { root, document } = installTestDom(t, { rootId: 'root', expose: ['HTMLElement'] });
  const confirmations = [];
  const cleanupCalls = [];
  const context = {
    api: {
      invokeCapability: async ({ capability, args }) => {
        if (capability === 'getStorageBreakdown') {
          return {
            value: {
              caches: { bytes: 2048, count: 2 },
              checkpoints: { bytes: 8192, count: 3 },
            },
          };
        }
        cleanupCalls.push({ capability, args });
        return { value: true };
      },
    },
    data: {},
    snapshot: null,
    pending: '',
    run: async () => undefined,
    refreshExtensions: async () => undefined,
    route: async () => undefined,
    setFast: async () => undefined,
    confirm: (opts) => confirmations.push(opts),
    notice: () => undefined,
    updaterState: { status: 'disabled' },
    checkDesktopUpdate: async () => undefined,
    installDesktopUpdate: async () => undefined,
  };

  await act(async () => {
    root.render(React.createElement(StoragePanel, context));
  });

  const badges = document.querySelectorAll('[data-irreversible="true"]');
  assert.ok(badges.length >= 1, 'irreversible categories must carry explicit badges');

  const cleanAllBtn = [...document.querySelectorAll('button')].find((b) => b.textContent.includes('Clean up all'));
  assert.ok(cleanAllBtn);
  await act(async () => {
    cleanAllBtn.click();
  });
  assert.equal(confirmations.length, 1);
  assert.equal(confirmations[0].danger, true);
  assert.match(confirmations[0].description, /Irreversible/);

  await act(async () => {
    await confirmations[0].onConfirm();
  });
  assert.equal(cleanupCalls.length, 1);
});

test('CheckpointsSection shows storage size and runs confirmed Clear all', async (t) => {
  const { root, document } = installTestDom(t, { rootId: 'root', expose: ['HTMLElement'] });
  const cleared = [];
  await act(async () => {
    root.render(
      React.createElement(CheckpointsSection, {
        projectPath: '/tmp/proj',
        checkpointCount: 4,
        storageBytes: 1024 * 1024 * 12,
        onConfirmClearAll: async () => true,
        onClearAll: async (project) => {
          cleared.push(project);
        },
      })
    );
  });

  assert.match(document.querySelector('[data-checkpoints-size]').textContent, /12\.0 MB/);
  const clearBtn = [...document.querySelectorAll('button')].find((b) => b.textContent.includes('Clear all'));
  await act(async () => {
    clearBtn.click();
  });
  assert.deepEqual(cleared, ['/tmp/proj']);
});

test('composer layout store separates PC/phone and New task/chat chip layouts', (t) => {
  installTestDom(t, { rootId: 'root' });
  resetComposerLayoutSurface('pc-chat');
  resetComposerLayoutSurface('phone-new');
  const toggled = toggleComposerLayoutChip('pc-chat', 'studio');
  assert.ok(toggled['pc-chat'].includes('studio'));
  const beforeOrder = [...getComposerLayoutPreferences()['pc-chat']];
  const moved = moveComposerLayoutChip('pc-chat', 'studio', -1);
  assert.equal(moved['pc-chat'].indexOf('studio'), beforeOrder.indexOf('studio') - 1);
  assert.notDeepEqual(moved['pc-chat'], moved['phone-new']);
});
