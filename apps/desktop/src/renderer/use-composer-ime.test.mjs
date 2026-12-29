import assert from 'node:assert/strict';
import test from 'node:test';
import React, { act, useRef, useState } from 'react';
import { installTestDom } from './test-support/test-dom.mjs';

test('Korean Hangul IME composition prevents premature Enter, Escape, history jumps, and caret clobbering', async (t) => {
  const dom = installTestDom(t, {
    rootId: 'root',
    expose: ['HTMLElement', 'HTMLTextAreaElement', 'KeyboardEvent', 'Event', 'CompositionEvent'],
  });
  const { isComposerComposing, isImeComposingEvent, useComposerIme } = await import('./use-composer-ime.ts');
  const { useComposerKeyboard } = await import('./use-composer-keyboard.ts');

  const sent = [];
  const carets = [];
  let composingRef;
  let draftState = '';

  function Harness() {
    const textarea = useRef(null);
    const [draft, setDraft] = useState('');
    draftState = draft;
    const draftRef = useRef('');
    const cRef = useRef(false);
    composingRef = cRef;
    const suppressRef = useRef(false);
    const navRef = useRef({ index: -1, seed: '' });
    const escapeRef = useRef(0);
    const imeNewline = useComposerIme({
      textarea,
      composingRef: cRef,
      suppressImeLineBreakRef: suppressRef,
      draftRef,
      setDraft,
      setCaretOffset: (offset) => carets.push(offset),
    });
    const list = { open: false, index: 0, setIndex() {}, setDismissed() {} };
    const { onKeyDown } = useComposerKeyboard({
      draft: { value: draft, set: setDraft, ref: draftRef, textarea, setCaretOffset: (o) => carets.push(o) },
      slash: { ...list, commands: [] },
      mention: { ...list, match: null, signature: '', items: [], loading: false, setResults() {} },
      skillMention: { ...list, match: null, signature: '', results: [] },
      selector: {
        ...list,
        hasTargets: false,
        setOpen() {},
        messages: [],
        openSelector() {},
        rewindToMessage: async () => {},
      },
      history: {
        entries: [{ text: 'previous prompt', attachments: [] }],
        navigation: navRef,
        seedAttachments: useRef([]),
        attachmentsRef: useRef([]),
        replaceAttachments() {},
      },
      runtime: { turnBusy: false, pendingSubmissionId: '', attachments: [], escapeClearAt: escapeRef, showNotice() {} },
      ime: { composing: cRef, suppressLineBreak: suppressRef, newline: imeNewline },
      actions: {
        send: async () => {
          sent.push(draftRef.current);
        },
        stop: async () => {},
        clearAttachments() {},
        acceptSuggestion: () => false,
      },
    });
    return React.createElement('textarea', {
      ref: textarea,
      value: draft,
      onChange: (event) => {
        draftRef.current = event.currentTarget.value;
        setDraft(event.currentTarget.value);
      },
      onKeyDown,
    });
  }

  await act(async () => dom.root.render(React.createElement(Harness)));
  const field = dom.document.querySelector('textarea');
  field.focus();

  // Verify pure helper detects all Korean/CJK IME signals.
  assert.equal(isImeComposingEvent({ isComposing: false, keyCode: 229, key: 'Process' }, { current: false }), true);
  assert.equal(isImeComposingEvent({ isComposing: true, keyCode: 13, key: 'Enter' }, { current: false }), true);
  assert.equal(isImeComposingEvent({ isComposing: false, keyCode: 13, key: 'Enter' }, { current: true }), true);
  assert.equal(isImeComposingEvent({ isComposing: false, keyCode: 13, key: 'Enter' }, { current: false }), false);

  // Start composing Hangul syllable.
  await act(async () => {
    field.dispatchEvent(new dom.window.Event('compositionstart', { bubbles: true }));
    field.value = '한';
    field.setSelectionRange(1, 1);
    field.dispatchEvent(new dom.window.Event('compositionupdate', { bubbles: true }));
  });
  assert.equal(composingRef.current, true);
  assert.equal(isComposerComposing(field), true);

  // Enter (keyCode 229), Escape, and ArrowUp during composition must NOT submit, clear, or pull history.
  for (const init of [
    { key: 'Enter', code: 'Enter', keyCode: 229, isComposing: true },
    { key: 'Escape', code: 'Escape', keyCode: 229, isComposing: true },
    { key: 'ArrowUp', code: 'ArrowUp', keyCode: 229, isComposing: true },
  ]) {
    await act(async () => {
      const ev = new dom.window.KeyboardEvent('keydown', { bubbles: true, cancelable: true, ...init });
      field.dispatchEvent(ev);
    });
  }
  assert.deepEqual(sent, [], 'composing Enter must not submit');
  assert.equal(field.value, '한', 'history ArrowUp or Escape must not overwrite composing Hangul');

  // End composition at caret 2 -> commits cleanly without jumping caret.
  await act(async () => {
    field.value = '한글';
    field.setSelectionRange(2, 2);
    field.dispatchEvent(new dom.window.Event('compositionend', { bubbles: true }));
  });
  assert.equal(composingRef.current, false);
  assert.equal(draftState, '한글');
  assert.equal(field.selectionStart, 2);
  assert.equal(carets.at(-1), 2);
});
