import assert from 'node:assert/strict';
import test from 'node:test';
import {
  BOTTOM_DOCK_MAX_HEIGHT,
  BOTTOM_DOCK_MIN_HEIGHT,
  clampBottomDockHeight,
  clearPreservedFlexibleViewStates,
  closeIndividualDiffTab,
  DEFAULT_FLEXIBLE_PANELS_LAYOUT,
  getPreservedFlexibleViewState,
  moveFlexibleView,
  openIndividualDiffTab,
  preserveFlexibleViewState,
  reorderFlexibleViewInZone,
  resetFlexiblePanelsLayout,
  resizeBottomDockHeight,
} from './flexible-panels.ts';
import { installTestDom } from './test-support/test-dom.mjs';

test('flexible panels stack, reorder, and move views across left dock, right panel, and split panes', () => {
  clearPreservedFlexibleViewStates();
  preserveFlexibleViewState('terminal', { scrollTop: 320, draft: 'npm test' });

  // Drag terminal from right panel into left dock stacked with files.
  let layout = moveFlexibleView(DEFAULT_FLEXIBLE_PANELS_LAYOUT, 'terminal', 'left-dock', {
    targetViewId: 'files',
    placement: 'stack',
  });
  assert.deepEqual(layout.zones['left-dock'][0], ['files', 'terminal']);
  assert.equal(
    layout.zones['right-panel'].some((stack) => stack.includes('terminal')),
    false
  );

  // Move usage into split-pane.
  layout = moveFlexibleView(layout, 'usage', 'split-pane');
  assert.deepEqual(layout.zones['split-pane'], [['usage']]);

  // Reorder diffs before changes in right-panel.
  layout = reorderFlexibleViewInZone(layout, 'right-panel', 'diffs', 'changes', 'before');
  assert.deepEqual(layout.zones['right-panel'], [['diffs'], ['changes']]);

  // Preserved scroll & draft survive moves.
  assert.deepEqual(getPreservedFlexibleViewState('terminal'), { scrollTop: 320, draft: 'npm test' });
});

test('individual diffs stay separate from the Changes file list and bottom dock height clamps safely', (t) => {
  installTestDom(t, { rootId: 'root' });
  let layout = openIndividualDiffTab(DEFAULT_FLEXIBLE_PANELS_LAYOUT, {
    id: 'diff-1',
    path: 'src/app.ts',
    source: 'unstaged',
  });
  layout = openIndividualDiffTab(layout, {
    id: 'diff-2',
    path: 'src/index.ts',
    source: 'staged',
  });
  assert.equal(layout.openDiffs.length, 2);
  assert.equal(layout.activeDiffId, 'diff-2');
  // Changes view remains intact in its own slot.
  assert.ok(layout.zones['right-panel'].some((stack) => stack.includes('changes')));

  layout = closeIndividualDiffTab(layout, 'diff-2');
  assert.equal(layout.activeDiffId, 'diff-1');

  assert.equal(clampBottomDockHeight(10), BOTTOM_DOCK_MIN_HEIGHT);
  assert.equal(clampBottomDockHeight(9999), BOTTOM_DOCK_MAX_HEIGHT);
  layout = resizeBottomDockHeight(layout, 420);
  assert.equal(layout.bottomDockHeight, 420);

  const reset = resetFlexiblePanelsLayout();
  assert.deepEqual(reset.zones, DEFAULT_FLEXIBLE_PANELS_LAYOUT.zones);
});
