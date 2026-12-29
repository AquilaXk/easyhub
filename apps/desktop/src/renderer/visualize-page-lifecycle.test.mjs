import assert from 'node:assert/strict';
import test from 'node:test';
import { JSDOM } from 'jsdom';

import {
  captureIframePageState,
  restoreIframePageState,
  VISUALIZE_HIDDEN_UNLOAD_MS,
  VISUALIZE_MAX_LIVE_PAGES,
  VisualizePageLifecycleManager,
} from './visualize-pane/page-lifecycle.ts';
import {
  applyVisualizeEvent,
  onVisualizeRevealRequested,
  releaseVisualizeSession,
  resetVisualizePanelMemory,
  setVisualizeOtherSidePanelOpen,
  visualizeUpdatedTabs,
} from './visualize-store.ts';

test('VisualizePageLifecycleManager enforces max-4 LRU and unloads hidden tabs after 10s with state save/restore', (t) => {
  t.mock.timers.enable({ apis: ['setTimeout'] });
  const snapshots = new Map([
    [
      't1',
      { scrollX: 0, scrollY: 420, fields: [{ key: 'id:q', tag: 'input', type: 'text', value: 'hello' }], savedAt: 1 },
    ],
    ['t2', { scrollX: 12, scrollY: 88, fields: [], savedAt: 2 }],
  ]);
  const manager = new VisualizePageLifecycleManager({
    maxLive: VISUALIZE_MAX_LIVE_PAGES,
    hiddenUnloadMs: VISUALIZE_HIDDEN_UNLOAD_MS,
    captureState: (id) => snapshots.get(id) ?? null,
  });

  manager.activate('t1');
  manager.activate('t2');
  manager.activate('t3');
  manager.activate('t4');
  assert.deepEqual(manager.liveTabIds(), ['t4', 't3', 't2', 't1']);

  // Activating a 5th tab evicts the least-recently-used tab (t1) and saves its state.
  manager.activate('t5');
  assert.equal(manager.liveTabIds().length, 4);
  assert.deepEqual(manager.liveTabIds(), ['t5', 't4', 't3', 't2']);
  assert.equal(manager.savedState('t1')?.scrollY, 420);

  // After 10s of inactivity, hidden tabs (t2, t3, t4) unload while the active tab (t5) remains live.
  t.mock.timers.tick(VISUALIZE_HIDDEN_UNLOAD_MS + 10);
  assert.deepEqual(manager.liveTabIds(), ['t5']);
  assert.equal(manager.savedState('t2')?.scrollY, 88);

  // Re-activating t1 remounts it and lets the pane consume its saved scroll + form state once.
  manager.activate('t1');
  assert.deepEqual(manager.liveTabIds(), ['t1', 't5']);
  const restored = manager.consumeSavedState('t1');
  assert.equal(restored?.scrollY, 420);
  assert.equal(restored?.fields[0]?.value, 'hello');
  assert.equal(manager.consumeSavedState('t1'), undefined);
  manager.dispose();
});

test('captureIframePageState and restoreIframePageState round-trip scroll and non-secret form state while skipping passwords', () => {
  const dom = new JSDOM(
    `<!doctype html><html><body>
      <input id="name" type="text" value="initial">
      <input id="secret" type="password" value="">
      <input id="agree" type="checkbox">
      <textarea id="notes">start</textarea>
      <select id="plan"><option value="a" selected>A</option><option value="b">B</option></select>
    </body></html>`
  );
  try {
    const doc = dom.window.document;
    let scrolledTo = null;
    const win = Object.assign(dom.window, {
      scrollX: 15,
      scrollY: 320,
      scrollTo: (x, y) => {
        scrolledTo = { x, y };
      },
    });
    doc.getElementById('name').value = 'updated';
    doc.getElementById('secret').value = 'never-save-this';
    doc.getElementById('agree').checked = true;
    doc.getElementById('notes').value = 'edited notes';
    doc.getElementById('plan').options[1].selected = true;
    doc.getElementById('plan').options[0].selected = false;

    const iframe = { contentWindow: win, contentDocument: doc };
    const captured = captureIframePageState(iframe);
    assert.ok(captured);
    assert.equal(captured.scrollX, 15);
    assert.equal(captured.scrollY, 320);
    assert.equal(
      captured.fields.some((f) => f.key === 'id:secret'),
      false,
      'password field never saved'
    );
    assert.equal(captured.fields.find((f) => f.key === 'id:name')?.value, 'updated');
    assert.equal(captured.fields.find((f) => f.key === 'id:agree')?.checked, true);

    // Reset DOM to simulate reload, then restore.
    doc.getElementById('name').value = 'initial';
    doc.getElementById('agree').checked = false;
    doc.getElementById('notes').value = 'start';
    doc.getElementById('plan').options[0].selected = true;
    doc.getElementById('plan').options[1].selected = false;

    assert.equal(restoreIframePageState(iframe, captured), true);
    assert.deepEqual(scrolledTo, { x: 15, y: 320 });
    assert.equal(doc.getElementById('name').value, 'updated');
    assert.equal(doc.getElementById('agree').checked, true);
    assert.equal(doc.getElementById('notes').value, 'edited notes');
    assert.equal(doc.getElementById('plan').options[1].selected, true);
  } finally {
    dom.window.close();
  }
});

test('turn-end Visualize reveal avoids covering another open side panel', () => {
  resetVisualizePanelMemory();
  releaseVisualizeSession('s-other');
  const reveals = [];
  const off = onVisualizeRevealRequested((sessionId) => reveals.push(sessionId));
  try {
    setVisualizeOtherSidePanelOpen('s-other', true);
    applyVisualizeEvent({
      sessionId: 's-other',
      reveal: true,
      tab: 'v1',
      state: {
        sessionId: 's-other',
        active: 'v1',
        tabs: [{ id: 'v1', label: 'chart.html', revision: 1, panes: [] }],
      },
    });
    assert.deepEqual(reveals, [], 'must not cover the other open side panel');
    assert.equal(visualizeUpdatedTabs('s-other').has('v1'), true, 'marks tab updated with dot instead');

    setVisualizeOtherSidePanelOpen('s-other', false);
    applyVisualizeEvent({
      sessionId: 's-other',
      reveal: true,
      tab: 'v1',
      state: {
        sessionId: 's-other',
        active: 'v1',
        tabs: [{ id: 'v1', label: 'chart.html', revision: 2, panes: [] }],
      },
    });
    assert.deepEqual(reveals, ['s-other']);
  } finally {
    setVisualizeOtherSidePanelOpen('s-other', false);
    off();
    releaseVisualizeSession('s-other');
    resetVisualizePanelMemory();
  }
});
