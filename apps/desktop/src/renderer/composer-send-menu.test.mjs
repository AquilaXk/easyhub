import assert from 'node:assert/strict';
import test from 'node:test';
import React, { act } from 'react';
import { installTestDom } from './test-support/test-dom.mjs';

test('Send menu opens on right-click and 450ms long-press when busy, offering Insert now and Run after this task', async (t) => {
  const dom = installTestDom(t, {
    rootId: 'root',
    expose: ['HTMLElement', 'MouseEvent', 'KeyboardEvent', 'Event'],
  });
  const { ComposerSendMenu, SEND_MENU_LONG_PRESS_MS } = await import('./composer-send-menu.tsx');

  assert.equal(SEND_MENU_LONG_PRESS_MS, 450);
  const actions = [];
  const render = (enabled) =>
    act(async () =>
      dom.root.render(
        React.createElement(
          ComposerSendMenu,
          {
            enabled,
            onInsertNow: () => actions.push('insert-now'),
            onRunAfterTask: () => actions.push('run-after'),
          },
          React.createElement('button', { type: 'submit', className: 'send-button' }, 'Send')
        )
      )
    );

  // Disabled when idle: right-click does nothing.
  await render(false);
  const host = () => dom.document.querySelector('.composer-send-menu-host');
  await act(async () => {
    host().dispatchEvent(new dom.window.MouseEvent('contextmenu', { bubbles: true, cancelable: true }));
  });
  assert.equal(dom.document.querySelector('[role="menu"]'), null);

  // Enabled when busy: right-click opens accessible menu with both actions.
  await render(true);
  await act(async () => {
    host().dispatchEvent(new dom.window.MouseEvent('contextmenu', { bubbles: true, cancelable: true }));
  });
  const menu = dom.document.querySelector('[role="menu"]');
  assert.ok(menu);
  const items = [...menu.querySelectorAll('[role="menuitem"]')].map((node) =>
    node.querySelector('.composer-send-menu-label').textContent.trim()
  );
  assert.deepEqual(items, ['Insert now', 'Run after this task']);

  await act(async () => menu.querySelector('[data-action="insert-now"]').click());
  assert.deepEqual(actions, ['insert-now']);
  assert.equal(dom.document.querySelector('[role="menu"]'), null);

  // Long-press (450ms) opens the menu too.
  await act(async () => {
    host().dispatchEvent(
      new dom.window.MouseEvent('pointerdown', { bubbles: true, button: 0, clientX: 20, clientY: 20 })
    );
    await new Promise((resolve) => setTimeout(resolve, SEND_MENU_LONG_PRESS_MS + 40));
  });
  const longPressMenu = dom.document.querySelector('[role="menu"]');
  assert.ok(longPressMenu, 'long-press opens menu');
  await act(async () => longPressMenu.querySelector('[data-action="run-after"]').click());
  assert.deepEqual(actions, ['insert-now', 'run-after']);
});
