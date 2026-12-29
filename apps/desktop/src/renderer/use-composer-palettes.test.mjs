import assert from 'node:assert/strict';
import test from 'node:test';
import React, { act } from 'react';
import { installTestDom } from './test-support/test-dom.mjs';

test('slash and @ mention palettes open reliably after transitioning from New task draft to active session', async (t) => {
  const dom = installTestDom(t, {
    rootId: 'root',
    expose: ['HTMLElement', 'Event'],
  });
  dom.window.easyhubDesktop = {
    searchProjectFiles: async () => ['src/app.ts'],
    gitStatus: async () => ({ files: [] }),
    statProjectFile: async () => null,
  };
  const { useComposerPalettes } = await import('./use-composer-palettes.ts');

  let latest;
  function Harness({ draft, identityScope, composerFocused }) {
    latest = useComposerPalettes({
      draft,
      identityScope,
      projectScope: '/repo',
      paneActive: true,
      transitioning: false,
      composerFocused,
      selectorOpen: false,
      skills: [],
      userMessages: [],
    });
    return null;
  }

  // 1. In New task draft, user types `/` and dismisses it, then types `@` and dismisses it.
  await act(async () =>
    dom.root.render(React.createElement(Harness, { draft: '/', identityScope: 'draft:1', composerFocused: true }))
  );
  await act(async () => latest.setCaretOffset(1));
  assert.equal(latest.slash.open, true);
  await act(async () => latest.slash.setDismissed('/'));
  assert.equal(latest.slash.open, false);

  await act(async () =>
    dom.root.render(React.createElement(Harness, { draft: '@', identityScope: 'draft:1', composerFocused: true }))
  );
  await act(async () => latest.setCaretOffset(1));
  assert.equal(latest.mention.open, true);
  await act(async () => latest.mention.setDismissed(latest.mention.signature));
  assert.equal(latest.mention.open, false);

  // 2. First message sends -> draft empties and promotes to active session `sess_42`.
  await act(async () =>
    dom.root.render(React.createElement(Harness, { draft: '', identityScope: 'sess_42', composerFocused: true }))
  );

  // 3. Typing `/` right after first message opens slash palette cleanly.
  await act(async () =>
    dom.root.render(React.createElement(Harness, { draft: '/', identityScope: 'sess_42', composerFocused: true }))
  );
  await act(async () => latest.setCaretOffset(1));
  assert.equal(latest.slash.open, true, '/ palette must open after first message');

  // 4. Typing `@` right after first message opens mention palette cleanly.
  await act(async () =>
    dom.root.render(React.createElement(Harness, { draft: '@', identityScope: 'sess_42', composerFocused: true }))
  );
  await act(async () => latest.setCaretOffset(1));
  assert.equal(latest.mention.open, true, '@ palette must open after first message');
});
