import assert from 'node:assert/strict';
import test from 'node:test';
import React, { act, useRef } from 'react';
import { installTestDom } from './test-support/test-dom.mjs';

test('New task first-message send proceeds cleanly when no Main model is saved yet and reports pre-send title', async (t) => {
  const dom = installTestDom(t, {
    rootId: 'root',
    expose: ['Element', 'HTMLElement', 'Node', 'Event', 'CustomEvent'],
  });
  const { useComposerSubmission } = await import('./use-composer-submission.ts');
  const { OPEN_MODEL_PICKER_EVENT } = await import('./model-picker-event.ts');

  let pickerCalls = 0;
  let fallbackCalls = 0;
  let submittedTitle = '';
  const submitted = [];
  const onPicker = (event) => {
    pickerCalls += 1;
    event.preventDefault();
  };
  dom.window.addEventListener(OPEN_MODEL_PICKER_EVENT, onPicker);
  t.after(() => dom.window.removeEventListener(OPEN_MODEL_PICKER_EVENT, onPicker));

  let send;
  function Harness() {
    ({ send } = useComposerSubmission({
      turnBusy: false,
      commandBusy: false,
      draftMode: true,
      recoveryScope: 'new-task-fallback',
      identityScope: 'draft:fallback-1',
      textarea: { current: { value: 'Bootstrap my project' } },
      draftRef: { current: 'Bootstrap my project' },
      attachmentsRef: { current: [] },
      pendingLoads: { current: 0 },
      transitioningRef: { current: false },
      composingRef: { current: false },
      submittingRef: { current: false },
      submissionRetryRef: { current: null },
      mountedRef: { current: true },
      historyNavigation: { current: { index: -1, seed: '' } },
      setDraft() {},
      setSubmitting() {},
      setSubmissionRecoveryVersion() {},
      clearNotice() {},
      showNotice() {},
      setAttachmentError() {},
      removeAttachments() {},
      mergeRestoredAttachments: (_restored, text) => text,
      restoredAttachments: (_value, text) => ({ attachments: [], text }),
      executeSlash: async () => false,
      rememberPrompt() {},
      submit: async (content) => {
        submitted.push(content);
        return true;
      },
      abort: async () => ({}),
      modelMissing: true,
      resolveFallbackModel: () => {
        fallbackCalls += 1;
      },
      draftTitle: 'Refactor auth flow',
      onDraftTitleSubmitted: (title) => {
        submittedTitle = title;
      },
    }));
    return null;
  }

  await act(async () => dom.root.render(React.createElement(Harness)));
  await act(async () => {
    await send('', 'form-submit');
  });

  assert.equal(pickerCalls, 0, 'New task must not silently block on model picker');
  assert.equal(fallbackCalls, 1, 'fallback model resolver is invoked');
  assert.deepEqual(submitted, ['Bootstrap my project']);
  assert.equal(submittedTitle, 'Refactor auth flow');
});

test('SessionRail FLIP glide computes vertical deltas and respects prefers-reduced-motion', async (t) => {
  const dom = installTestDom(t, {
    rootId: 'root',
    expose: ['HTMLElement', 'Node', 'Event'],
  });
  let reducedMotion = false;
  dom.window.matchMedia = () => ({ matches: reducedMotion, addEventListener() {}, removeEventListener() {} });

  const animated = [];
  dom.window.HTMLElement.prototype.animate = function animate(keyframes) {
    animated.push({ category: this.dataset.category, keyframes });
    return { cancel() {} };
  };

  const { computeFlipDeltas, useSessionRailFlipGlide } = await import('./SessionRail.tsx');

  const deltas = computeFlipDeltas(
    new Map([
      ['info', 0],
      ['agents', 120],
      ['git', 240],
    ]),
    new Map([
      ['info', 0],
      ['agents', 180],
      ['git', 120],
    ])
  );
  assert.deepEqual(
    [...deltas.entries()],
    [
      ['agents', -60],
      ['git', 120],
    ]
  );

  let tops = { info: 0, git: 100 };
  function RailHarness({ session, settling, order }) {
    const ref = useRef(null);
    useSessionRailFlipGlide(ref, session, settling, order.join(','));
    return React.createElement(
      'div',
      { ref },
      order.map((cat) =>
        React.createElement('section', {
          key: cat,
          'data-category': cat,
          ref: (node) => {
            if (node) node.getBoundingClientRect = () => ({ top: tops[cat] ?? 0 });
          },
        })
      )
    );
  }

  await act(async () =>
    dom.root.render(React.createElement(RailHarness, { session: 's1', settling: false, order: ['info', 'git'] }))
  );
  assert.equal(animated.length, 0, 'initial mount does not glide');

  tops = { info: 100, git: 0 };
  await act(async () =>
    dom.root.render(React.createElement(RailHarness, { session: 's1', settling: false, order: ['git', 'info'] }))
  );
  assert.equal(animated.length, 2, 'reordered categories glide via FLIP');
  assert.deepEqual(
    animated.map((entry) => [entry.category, entry.keyframes[0].transform]),
    [
      ['git', 'translateY(100px)'],
      ['info', 'translateY(-100px)'],
    ]
  );

  // Reduced motion disables FLIP glide.
  animated.length = 0;
  reducedMotion = true;
  tops = { info: 0, git: 100 };
  await act(async () =>
    dom.root.render(React.createElement(RailHarness, { session: 's1', settling: false, order: ['info', 'git'] }))
  );
  assert.equal(animated.length, 0, 'prefers-reduced-motion skips FLIP glide');
});
