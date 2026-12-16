import assert from 'node:assert/strict';
import test from 'node:test';
import React, { act } from 'react';
import { installTestDom } from './test-support/test-dom.mjs';

const INTERACTIVE_ROLES = new Set([
  'button',
  'link',
  'textbox',
  'searchbox',
  'checkbox',
  'radio',
  'switch',
  'combobox',
  'slider',
  'spinbutton',
  'option',
  'menuitem',
  'menuitemcheckbox',
  'menuitemradio',
  'tab',
  'treeitem',
]);

const NAMED_CONTAINER_ROLES = new Set(['dialog', 'alertdialog', 'menu', 'menubar', 'listbox', 'radiogroup']);

function collapse(text) {
  return String(text ?? '')
    .replace(/\s+/g, ' ')
    .trim();
}

function visibleText(node) {
  if (node.nodeType === 3) return node.nodeValue ?? '';
  if (node.nodeType !== 1) return '';
  if (node.getAttribute('aria-hidden') === 'true') return '';
  if (['SCRIPT', 'STYLE', 'TEMPLATE'].includes(node.tagName)) return '';
  return [...node.childNodes].map(visibleText).join(' ');
}

function isHidden(element) {
  for (let node = element; node?.getAttribute; node = node.parentElement) {
    if (node.hasAttribute('hidden')) return true;
    if (node.getAttribute('aria-hidden') === 'true') return true;
    if (node.hasAttribute('inert') || node.inert === true) return true;
  }
  return false;
}

function implicitRole(element) {
  const tag = element.tagName.toLowerCase();
  if (tag === 'button') return 'button';
  if (tag === 'textarea') return 'textbox';
  if (tag === 'select') return 'combobox';
  if (tag === 'a') return element.hasAttribute('href') ? 'link' : null;
  if (tag === 'summary') return 'button';
  if (tag === 'input') {
    const type = (element.getAttribute('type') || 'text').toLowerCase();
    if (type === 'hidden') return null;
    if (['button', 'submit', 'reset', 'image'].includes(type)) return 'button';
    if (type === 'checkbox') return 'checkbox';
    if (type === 'radio') return 'radio';
    if (type === 'range') return 'slider';
    if (type === 'number') return 'spinbutton';
    if (type === 'search') return 'searchbox';
    return 'textbox';
  }
  return null;
}

function roleOf(element) {
  const explicit = element.getAttribute('role');
  if (explicit) return explicit.trim().split(/\s+/)[0] || null;
  return implicitRole(element);
}

function labelledByText(element) {
  const ids = collapse(element.getAttribute('aria-labelledby')).split(' ').filter(Boolean);
  if (ids.length === 0) return '';
  return collapse(
    ids
      .map((id) => document.getElementById(id))
      .filter(Boolean)
      .map(visibleText)
      .join(' ')
  );
}

function accessibleName(element) {
  const fromLabelledBy = labelledByText(element);
  if (fromLabelledBy) return fromLabelledBy;
  const ariaLabel = collapse(element.getAttribute('aria-label'));
  if (ariaLabel) return ariaLabel;
  if (element.labels && element.labels.length > 0) {
    const labels = collapse([...element.labels].map(visibleText).join(' '));
    if (labels) return labels;
  }
  const tag = element.tagName.toLowerCase();
  if (tag === 'img') {
    const alt = collapse(element.getAttribute('alt'));
    if (alt) return alt;
  }
  if (tag === 'svg') {
    const title = element.querySelector('title');
    if (title) {
      const text = collapse(visibleText(title));
      if (text) return text;
    }
  }
  if (tag === 'input') {
    const type = (element.getAttribute('type') || 'text').toLowerCase();
    if (['button', 'submit', 'reset'].includes(type)) {
      const value = collapse(element.getAttribute('value'));
      if (value) return value;
    }
  }
  const text = collapse(visibleText(element));
  if (text) return text;
  return collapse(element.getAttribute('title'));
}

function assertNamedControls(root, label) {
  const candidates = root.querySelectorAll('[role], button, a[href], input, select, textarea, summary');
  for (const element of candidates) {
    if (isHidden(element)) continue;
    const role = roleOf(element);
    if (!role || role === 'presentation' || role === 'none') continue;
    if (!INTERACTIVE_ROLES.has(role) && !NAMED_CONTAINER_ROLES.has(role)) continue;
    const name = accessibleName(element);
    assert.ok(name, `${label}: ${role} <${element.tagName.toLowerCase()}> needs a non-empty accessible name`);
  }
}

async function assertFocusable(element, label) {
  assert.ok(element, `${label}: element exists`);
  assert.equal(isHidden(element), false, `${label}: visible to assistive technology`);
  assert.ok(element.tabIndex >= 0, `${label}: in the tab order`);
  await act(async () => element.focus());
  assert.equal(document.activeElement, element, `${label}: accepts keyboard focus`);
}

const noop = () => {};

async function mountComposer(t) {
  const dom = installTestDom(t, {
    html: '<!doctype html><body><main></main></body>',
    jsdom: { pretendToBeVisual: true },
    expose: [
      'navigator',
      'Node',
      'Element',
      'HTMLElement',
      'HTMLInputElement',
      'HTMLTextAreaElement',
      'HTMLButtonElement',
      'MutationObserver',
    ],
    globals: {
      ResizeObserver: class {
        observe() {}
        unobserve() {}
        disconnect() {}
      },
    },
  });
  const { window, document } = dom;
  window.matchMedia = () => ({ matches: false, addEventListener() {}, removeEventListener() {} });
  window.HTMLElement.prototype.scrollIntoView = () => {};
  window.easyhubDesktop = {
    invokeCapability: async (request) => {
      if (request.capability === 'getVoiceStatus') return { value: { installed: false } };
      if (request.capability === 'skillsStatus') return { value: { skills: [] } };
      if (request.capability === 'listAgents') return { value: [] };
      return { value: {} };
    },
    readCapabilities: async (requests) => requests.map(() => ({ ok: true, value: { skills: [] } })),
    searchProjectFiles: async () => [],
    setFast: async (enabled, sessionId) => ({ sessionId, fast: enabled }),
  };
  const { createRoot } = await import('react-dom/client');
  const { Composer } = await import('./Composer.tsx');
  const root = createRoot(document.querySelector('main'));
  const props = {
    turnBusy: false,
    commandBusy: false,
    transitioning: false,
    focusRequest: 0,
    historyScope: 'a11y-smoke',
    identityScope: 'a11y-smoke',
    recoveryScope: 'a11y-smoke',
    projectScope: '',
    sessionId: 'a11y-smoke',
    hasConversation: true,
    provider: 'openai-oauth',
    model: 'test-model',
    effort: 'medium',
    fast: false,
    fastCapable: true,
    paneActive: true,
    submit: async () => true,
    abort: async () => {},
    invokeResult: (action) => action(),
    applySnapshot: noop,
    onNewTask: noop,
    onClearToNewTask: noop,
    onResumeSession: noop,
    onOpenSessions: noop,
    onOpenProjects: noop,
    onOpenSettings: noop,
    onOpenCommandSurface: noop,
    dropTargetRef: { current: null },
  };
  await act(async () => root.render(React.createElement(Composer, props)));
  await act(async () => new Promise((resolve) => window.setTimeout(resolve, 10)));
  const key = async (name) => {
    await act(async () => {
      document.activeElement.dispatchEvent(
        new window.KeyboardEvent('keydown', { key: name, bubbles: true, cancelable: true })
      );
      document.activeElement.dispatchEvent(new window.KeyboardEvent('keyup', { key: name, bubbles: true }));
      await new Promise((resolve) => window.setTimeout(resolve, 0));
    });
  };
  return { window, document, root, key };
}

test('activity rail exposes named controls and a keyboard-operable sidebar menu', async (t) => {
  const dom = installTestDom(t, {
    html: '<!doctype html><div id="root"></div>',
    jsdom: { url: 'http://localhost/', pretendToBeVisual: true },
    expose: ['navigator', 'Element', 'HTMLElement', 'Node', 'Event', 'MouseEvent', 'KeyboardEvent'],
  });
  const { window, document } = dom;
  const { createRoot } = await import('react-dom/client');
  const { ActivityRailNavigation } = await import('./activity-rail-navigation.tsx');
  const root = createRoot(document.getElementById('root'));
  const entries = ['sessions', 'agents', 'schedules', 'workflows', 'projects'].map((id) => ({
    id,
    label: id,
    icon: () => React.createElement('span'),
  }));
  try {
    await act(async () =>
      root.render(
        React.createElement(ActivityRailNavigation, {
          entries,
          activeId: 'agents',
          onSelect: noop,
        })
      )
    );
    const rail = document.getElementById('root');
    assertNamedControls(rail, 'activity rail');
    const more = rail.querySelector('[data-activity-more]');
    assert.equal(roleOf(more), 'button');
    assert.equal(accessibleName(more), 'More');
    assert.equal(more.getAttribute('aria-haspopup'), 'menu');
    assert.equal(more.getAttribute('aria-expanded'), 'false');
    await assertFocusable(more, 'activity rail More button');
    for (const id of entries.map((entry) => entry.id)) {
      const button = rail.querySelector(`[data-side-view="${id}"]`);
      assert.equal(roleOf(button), 'button');
      assert.equal(accessibleName(button), id);
      await assertFocusable(button, `activity rail ${id} button`);
    }

    await act(async () => {
      more.focus();
      more.click();
      await new Promise((resolve) => window.setTimeout(resolve, 0));
    });
    const menu = document.body.querySelector('.dock-scm-context-menu[role="menu"]');
    assert.ok(menu, 'More opens a menu');
    assert.equal(accessibleName(menu), 'Sidebar');
    assert.equal(more.getAttribute('aria-expanded'), 'true');
    assertNamedControls(document.body, 'activity rail menu');
    const firstItem = document.activeElement;
    assert.ok(['menuitem', 'menuitemcheckbox', 'menuitemradio'].includes(roleOf(firstItem)));
    assert.ok(accessibleName(firstItem));

    await act(async () => {
      firstItem.dispatchEvent(
        new window.KeyboardEvent('keydown', { key: 'ArrowDown', bubbles: true, cancelable: true })
      );
    });
    assert.notEqual(document.activeElement, firstItem, 'ArrowDown moves focus between menu items');
    assert.ok(['menuitem', 'menuitemcheckbox', 'menuitemradio'].includes(roleOf(document.activeElement)));
    assert.ok(accessibleName(document.activeElement));

    await act(async () => {
      document.dispatchEvent(new window.KeyboardEvent('keydown', { key: 'Escape', bubbles: true, cancelable: true }));
    });
    assert.equal(document.body.querySelector('.dock-scm-context-menu'), null);
    assert.equal(more.getAttribute('aria-expanded'), 'false');
    assert.equal(document.activeElement, more, 'Escape returns focus to the menu trigger');
  } finally {
    await act(async () => root.unmount());
  }
});

test('composer exposes named controls and a keyboard-driven slash palette', async (t) => {
  const { window, document, root, key } = await mountComposer(t);
  try {
    const input = document.querySelector('textarea');
    assert.equal(roleOf(input), 'textbox');
    assert.equal(accessibleName(input), 'Write a message');
    await assertFocusable(input, 'composer message field');
    assertNamedControls(document.body, 'composer');
    const send = document.querySelector('.send-button');
    assert.equal(roleOf(send), 'button');
    assert.equal(accessibleName(send), 'Send message');
    assert.equal(send.disabled, true);

    await act(async () => {
      input.focus();
      Object.getOwnPropertyDescriptor(window.HTMLTextAreaElement.prototype, 'value').set.call(input, '/');
      input.setSelectionRange(1, 1);
      input.dispatchEvent(new window.Event('input', { bubbles: true }));
    });
    const palette = document.getElementById('composer-slash-palette');
    assert.ok(palette);
    assert.equal(roleOf(palette), 'listbox');
    assert.equal(accessibleName(palette), 'Slash commands');
    assert.equal(input.getAttribute('aria-controls'), 'composer-slash-palette');
    assert.equal(input.getAttribute('aria-expanded'), 'true');
    assertNamedControls(palette, 'slash palette');
    const options = [...palette.querySelectorAll('[role="option"]')];
    assert.ok(options.length > 0);
    for (const option of options) {
      assert.equal(roleOf(option), 'option');
      assert.ok(accessibleName(option).startsWith('/'));
    }
    const selected = () => palette.querySelector('[role="option"][aria-selected="true"]');
    const first = selected();
    assert.ok(first);
    await key('ArrowDown');
    assert.notEqual(selected(), first, 'ArrowDown moves the selected option');
    await key('Tab');
    assert.equal(document.getElementById('composer-slash-palette'), null);
    assert.ok(input.value.startsWith('/'));
    assert.equal(document.activeElement, input, 'completing a command keeps focus in the composer');
    assert.equal(input.getAttribute('aria-expanded'), 'false');
  } finally {
    await act(async () => root.unmount());
  }
});

test('question card exposes named roles, options, input, and keyboard navigation', async (t) => {
  const dom = installTestDom(t, {
    html: '<!doctype html><div id="root"></div>',
    jsdom: { url: 'https://easyhub.test/', pretendToBeVisual: true },
    expose: [
      'HTMLElement',
      'HTMLInputElement',
      'HTMLTextAreaElement',
      'HTMLSelectElement',
      'HTMLButtonElement',
      'Element',
      'Node',
      'Event',
      'MouseEvent',
      'KeyboardEvent',
    ],
  });
  const { window, document } = dom;
  window.Element.prototype.scrollIntoView = () => {};
  const { createRoot } = await import('react-dom/client');
  const { QuestionCard } = await import('./QuestionCard.tsx');
  const decisions = [];
  const root = createRoot(document.getElementById('root'));
  const questions = [
    {
      question: 'Which target?',
      header: 'Deploy',
      multi_select: true,
      options: [
        { label: 'Staging', description: 'Safe' },
        { label: 'Production', description: 'Live' },
      ],
    },
  ];
  try {
    await act(async () =>
      root.render(
        React.createElement(QuestionCard, {
          questions,
          resolve: async (decision) => {
            decisions.push(decision);
            return true;
          },
        })
      )
    );
    const cardRoot = document.getElementById('root');
    assertNamedControls(cardRoot, 'question card');
    const card = cardRoot.querySelector('.question-card');
    assert.equal(roleOf(card), 'group');
    assert.equal(accessibleName(card), 'Agent question');
    const group = cardRoot.querySelector('.question-options');
    assert.equal(roleOf(group), 'group');
    assert.equal(accessibleName(group), 'Options');
    const options = [...group.querySelectorAll('.question-option')];
    assert.equal(options.length, 2);
    for (const [index, option] of options.entries()) {
      assert.equal(roleOf(option), 'checkbox');
      assert.equal(option.getAttribute('aria-checked'), 'false');
      assert.match(accessibleName(option), new RegExp(questions[0].options[index].label));
      await assertFocusable(option, `question option ${index}`);
    }
    const other = cardRoot.querySelector('.question-other input');
    assert.equal(roleOf(other), 'textbox');
    assert.equal(accessibleName(other), 'Type your own answer');
    await assertFocusable(other, 'question free-text input');
    const close = cardRoot.querySelector('.question-close');
    assert.equal(roleOf(close), 'button');
    assert.equal(accessibleName(close), 'Close question');
    await assertFocusable(close, 'question close button');

    await act(async () => {
      options[0].focus();
      options[0].dispatchEvent(
        new window.KeyboardEvent('keydown', { key: 'ArrowDown', bubbles: true, cancelable: true })
      );
    });
    assert.equal(document.activeElement, options[1], 'ArrowDown moves focus to the next option');

    await act(async () => {
      options[1].dispatchEvent(new window.MouseEvent('click', { bubbles: true }));
    });
    assert.equal(options[1].getAttribute('aria-checked'), 'true');
    const primary = cardRoot.querySelector('[data-primary]');
    assert.equal(roleOf(primary), 'button');
    assert.ok(accessibleName(primary));
    await assertFocusable(primary, 'question primary action');
    await act(async () => {
      primary.click();
    });
    assert.equal(decisions.length, 1);
    assert.equal(decisions[0].approved, true);
    assert.deepEqual(decisions[0].answers, [{ selected: ['Production'] }]);
  } finally {
    await act(async () => root.unmount());
  }
});
