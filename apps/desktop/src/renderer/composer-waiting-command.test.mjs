import assert from 'node:assert/strict';
import test from 'node:test';
import React, { act } from 'react';
import { installTestDom } from './test-support/test-dom.mjs';

test('detectWaitingCommand identifies interactive stdin prompts and renders card with "may be asking" pill', async (t) => {
  const dom = installTestDom(t, {
    rootId: 'root',
    expose: ['HTMLElement', 'HTMLInputElement', 'Event'],
  });
  const { ComposerWaitingCommandCard, detectWaitingCommand, looksLikeInputPrompt } = await import(
    './composer-waiting-command.tsx'
  );

  assert.equal(looksLikeInputPrompt('Proceed with install? [y/N]'), true);
  assert.equal(looksLikeInputPrompt('Enter passphrase:'), true);
  assert.equal(looksLikeInputPrompt('Compiled 42 modules in 1.2s'), false);

  const detected = detectWaitingCommand([
    { id: 'job-1', command: 'npm install', lastLine: 'Proceed? [y/N]', finished: false },
  ]);
  assert.deepEqual(detected, {
    id: 'job-1',
    command: 'npm install',
    prompt: 'Proceed? [y/N]',
    mayBeAsking: true,
  });

  const sent = [];
  const dismissed = [];
  await act(async () =>
    dom.root.render(
      React.createElement(ComposerWaitingCommandCard, {
        waiting: detected,
        onSendLine: (id, line) => sent.push([id, line]),
        onDismiss: (id) => dismissed.push(id),
      })
    )
  );

  assert.equal(dom.document.querySelector('.composer-waiting-pill')?.textContent.trim(), 'may be asking');
  assert.equal(
    dom.document.querySelector('.composer-waiting-summary')?.textContent.trim(),
    'Install dependencies with npm'
  );
  assert.equal(dom.document.querySelector('.composer-waiting-prompt')?.textContent, 'Proceed? [y/N]');

  const input = dom.document.querySelector('.composer-waiting-input');
  await act(async () => {
    Object.getOwnPropertyDescriptor(dom.window.HTMLInputElement.prototype, 'value').set.call(input, 'y');
    input.dispatchEvent(new dom.window.Event('input', { bubbles: true }));
  });
  await act(async () => {
    dom.document.querySelector('.composer-waiting-send').click();
  });
  assert.deepEqual(sent, [['job-1', 'y']]);
  assert.equal(input.value, '');

  await act(async () => {
    dom.document.querySelector('.composer-waiting-dismiss').click();
  });
  assert.deepEqual(dismissed, ['job-1']);
});
