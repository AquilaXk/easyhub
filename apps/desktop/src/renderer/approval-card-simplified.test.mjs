import assert from 'node:assert/strict';
import test from 'node:test';
import React, { act } from 'react';
import { installTestDom } from './test-support/test-dom.mjs';

test('ApprovalCard simplifies choices to Deny, Allow once, and at most one persistent allow option', async (t) => {
  const dom = installTestDom(t, {
    rootId: 'root',
    expose: ['Element', 'Node', 'HTMLElement', 'HTMLButtonElement', 'Event', 'KeyboardEvent'],
  });
  dom.window.Element.prototype.scrollIntoView = () => {};
  dom.window.document.hasFocus = () => true;
  const { ApprovalCard } = await import('./ApprovalCard.tsx');

  const multiRemember = {
    id: 'a-multi',
    kind: 'approval',
    name: 'shell',
    args: { command: 'npm test' },
    remember: ['once', 'session', 'agent', 'always'],
  };

  await act(async () =>
    dom.root.render(React.createElement(ApprovalCard, { approval: multiRemember, resolve: async () => true }))
  );

  const buttons = [...dom.document.querySelectorAll('.approval-buttons .approval-button')];
  const labels = buttons.map((b) => b.querySelector('.approval-button-label').textContent.trim());
  assert.deepEqual(labels, ['Deny', 'Allow for this conversation', 'Allow just once']);
  assert.equal(
    buttons.filter((b) => b.dataset.tone === 'primary').length,
    1,
    'safe command highlights Allow just once as primary'
  );
  assert.equal(dom.document.querySelector('.approval-detail')?.textContent, 'npm test');
});

test('ApprovalCard never primary-styles destructive actions, strips persistent allow, and keeps raw command visible', async (t) => {
  const dom = installTestDom(t, {
    rootId: 'root',
    expose: ['Element', 'Node', 'HTMLElement', 'HTMLButtonElement', 'Event', 'KeyboardEvent'],
  });
  dom.window.Element.prototype.scrollIntoView = () => {};
  dom.window.document.hasFocus = () => true;
  const { ApprovalCard } = await import('./ApprovalCard.tsx');

  for (const command of ['rm -rf ./build', 'git push --force origin main', 'git reset --hard HEAD~1']) {
    await act(async () =>
      dom.root.render(
        React.createElement(ApprovalCard, {
          approval: {
            id: `dest-${command}`,
            kind: 'approval',
            name: 'shell',
            args: { command },
            remember: ['once', 'session', 'always'],
          },
          resolve: async () => true,
        })
      )
    );
    const buttons = [...dom.document.querySelectorAll('.approval-buttons .approval-button')];
    const labels = buttons.map((b) => b.querySelector('.approval-button-label').textContent.trim());
    assert.deepEqual(labels, ['Deny', 'Allow just once'], `${command}: no persistent allow buttons`);
    assert.equal(
      buttons.some((b) => b.dataset.tone === 'primary'),
      false,
      `${command}: destructive allow must NEVER be primary-styled`
    );
    assert.equal(dom.document.querySelector('.approval-detail')?.textContent, command, 'raw command stays visible');
  }
});
