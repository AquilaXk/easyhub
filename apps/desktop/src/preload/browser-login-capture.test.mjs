import assert from 'node:assert/strict';
import test from 'node:test';
import { JSDOM } from 'jsdom';

import {
  installBrowserLoginCapture,
  MAX_LOGIN_PASSWORD_CHARS,
  MAX_LOGIN_USERNAME_CHARS,
} from './browser-login-capture.ts';

function setupDom(html, options = {}) {
  const dom = new JSDOM(html, { url: 'https://app.example.com/login' });
  const signals = [];
  let nowMs = 1_000;
  const uninstall = installBrowserLoginCapture({
    document: dom.window.document,
    window: dom.window,
    send: (signal) => signals.push(signal),
    now: () => nowMs,
    settleDelayMs: options.settleDelayMs ?? 30,
  });
  return {
    dom,
    signals,
    advance(ms) {
      nowMs += ms;
    },
    cleanup() {
      uninstall();
      dom.window.close();
    },
  };
}

test('captures standard form submit with username and password', () => {
  const { dom, signals, cleanup } = setupDom(`
    <form id="f">
      <input name="email" type="email" value="alice@example.com" />
      <input name="password" type="password" value="s3cr3t!" />
      <button type="submit">Sign in</button>
    </form>
  `);
  try {
    const form = dom.window.document.getElementById('f');
    form.dispatchEvent(new dom.window.Event('submit', { bubbles: true, cancelable: true }));
    assert.deepEqual(signals, [{ kind: 'submit', username: 'alice@example.com', password: 's3cr3t!' }]);
  } finally {
    cleanup();
  }
});

test('coalesces submit button click immediately followed by form submit event', () => {
  const { dom, signals, cleanup } = setupDom(`
    <form id="f">
      <input autocomplete="username" value="bob" />
      <input type="password" value="pw-123" />
      <button id="btn" type="submit">Go</button>
    </form>
  `);
  try {
    const btn = dom.window.document.getElementById('btn');
    const form = dom.window.document.getElementById('f');
    btn.dispatchEvent(new dom.window.MouseEvent('click', { bubbles: true }));
    form.dispatchEvent(new dom.window.Event('submit', { bubbles: true }));
    assert.equal(signals.length, 1);
    assert.deepEqual(signals[0], { kind: 'submit', username: 'bob', password: 'pw-123' });
  } finally {
    cleanup();
  }
});

test('captures Enter key submission in an SPA form without <form> submit', async () => {
  const { dom, signals, cleanup } = setupDom(
    `
    <div id="modal">
      <input id="u" type="text" name="username" value="spa-user" />
      <input id="p" type="password" value="spa-pass" />
    </div>
  `,
    { settleDelayMs: 25 }
  );
  try {
    const pw = dom.window.document.getElementById('p');
    pw.dispatchEvent(new dom.window.KeyboardEvent('keydown', { key: 'Enter', bubbles: true }));
    assert.deepEqual(signals, [{ kind: 'submit', username: 'spa-user', password: 'spa-pass' }]);
    // Simulate SPA closing the login modal after fetch succeeds.
    dom.window.document.getElementById('modal').remove();
    await new Promise((resolve) => setTimeout(resolve, 60));
    assert.deepEqual(signals, [
      { kind: 'submit', username: 'spa-user', password: 'spa-pass' },
      { kind: 'settled' },
    ]);
  } finally {
    cleanup();
  }
});

test('does not emit settled when password field stays visible (e.g. inline validation error)', async () => {
  const { dom, signals, cleanup } = setupDom(
    `
    <form id="f">
      <input name="user" value="alice" />
      <input id="p" type="password" value="wrong" />
    </form>
  `,
    { settleDelayMs: 25 }
  );
  try {
    dom.window.document.getElementById('f').dispatchEvent(new dom.window.Event('submit', { bubbles: true }));
    await new Promise((resolve) => setTimeout(resolve, 60));
    assert.deepEqual(signals, [{ kind: 'submit', username: 'alice', password: 'wrong' }]);
  } finally {
    cleanup();
  }
});

test('captures step-1 username when no password field is present yet, and hidden username on step 2', () => {
  const step1 = setupDom(`
    <form id="f1">
      <input type="email" autocomplete="username" value="two-step@example.com" />
      <button type="submit">Next</button>
    </form>
  `);
  try {
    step1.dom.window.document.getElementById('f1').dispatchEvent(new step1.dom.window.Event('submit', { bubbles: true }));
    assert.deepEqual(step1.signals, [{ kind: 'username', username: 'two-step@example.com' }]);
  } finally {
    step1.cleanup();
  }

  const step2 = setupDom(`
    <form id="f2">
      <input type="hidden" autocomplete="username" value="two-step@example.com" />
      <input type="password" value="step2-pw" />
    </form>
  `);
  try {
    step2.dom.window.document.getElementById('f2').dispatchEvent(new step2.dom.window.Event('submit', { bubbles: true }));
    assert.deepEqual(step2.signals, [{ kind: 'submit', username: 'two-step@example.com', password: 'step2-pw' }]);
  } finally {
    step2.cleanup();
  }
});

test('ignores one-time-code passwords, mismatched confirmation passwords, and oversized/control-char inputs', () => {
  const otp = setupDom(`
    <form id="f">
      <input name="email" value="alice@example.com" />
      <input type="password" autocomplete="one-time-code" value="123456" />
    </form>
  `);
  try {
    otp.dom.window.document.getElementById('f').dispatchEvent(new otp.dom.window.Event('submit', { bubbles: true }));
    assert.deepEqual(otp.signals, [{ kind: 'username', username: 'alice@example.com' }]);
  } finally {
    otp.cleanup();
  }

  const mismatch = setupDom(`
    <form id="f">
      <input name="email" value="alice@example.com" />
      <input type="password" autocomplete="new-password" value="pass-a" />
      <input type="password" autocomplete="new-password" value="pass-b" />
    </form>
  `);
  try {
    mismatch.dom.window.document.getElementById('f').dispatchEvent(new mismatch.dom.window.Event('submit', { bubbles: true }));
    assert.deepEqual(mismatch.signals, [{ kind: 'username', username: 'alice@example.com' }]);
  } finally {
    mismatch.cleanup();
  }

  const oversized = setupDom(`
    <form id="f">
      <input id="u" name="email" value="ok" />
      <input id="p" type="password" value="ok" />
    </form>
  `);
  try {
    oversized.dom.window.document.getElementById('u').value = 'a'.repeat(MAX_LOGIN_USERNAME_CHARS + 1);
    oversized.dom.window.document.getElementById('p').value = 'p'.repeat(MAX_LOGIN_PASSWORD_CHARS + 1);
    oversized.dom.window.document.getElementById('f').dispatchEvent(new oversized.dom.window.Event('submit', { bubbles: true }));
    assert.deepEqual(oversized.signals, []);
  } finally {
    oversized.cleanup();
  }
});

test('ignores modal close/cancel/show-password buttons, unrelated forms, and unrelated search Enter presses', async () => {
  const { dom, signals, cleanup } = setupDom(
    `
    <header>
      <input id="search" type="search" value="query" />
      <button id="cookie" type="button">Accept cookies</button>
    </header>
    <form id="other-form">
      <input id="q" type="text" value="hello" />
      <button id="other-submit" type="submit">Search</button>
    </form>
    <div id="modal">
      <button id="close" type="button" aria-label="Close">×</button>
      <button id="cancel" type="button">Cancel</button>
      <form id="login-form">
        <input name="email" type="email" value="alice@example.com" />
        <input name="password" type="password" value="s3cr3t!" />
        <button id="toggle" type="button" aria-label="Show password">Show</button>
        <button id="submit" type="submit">Sign in</button>
      </form>
    </div>
  `,
    { settleDelayMs: 25 }
  );
  try {
    const doc = dom.window.document;
    // Clicking show-password toggle, cancel, close, or cookie banner must not capture.
    doc.getElementById('toggle').dispatchEvent(new dom.window.MouseEvent('click', { bubbles: true }));
    doc.getElementById('cancel').dispatchEvent(new dom.window.MouseEvent('click', { bubbles: true }));
    doc.getElementById('cookie').dispatchEvent(new dom.window.MouseEvent('click', { bubbles: true }));
    doc.getElementById('close').dispatchEvent(new dom.window.MouseEvent('click', { bubbles: true }));
    // Submitting an unrelated form or pressing Enter in search must not capture the login form.
    doc.getElementById('other-form').dispatchEvent(new dom.window.Event('submit', { bubbles: true }));
    doc.getElementById('search').dispatchEvent(new dom.window.KeyboardEvent('keydown', { key: 'Enter', bubbles: true }));
    // Even if the modal is then closed/removed, no settled signal fires.
    doc.getElementById('modal').remove();
    await new Promise((resolve) => setTimeout(resolve, 60));
    assert.deepEqual(signals, []);
  } finally {
    cleanup();
  }
});

test('captures SPA div login button click inside the login container when no <form> exists', async () => {
  const { dom, signals, cleanup } = setupDom(
    `
    <div id="card">
      <input name="username" type="email" value="spa@example.com" />
      <input type="password" value="spa-secret" />
      <button id="go" type="button">Sign in</button>
    </div>
  `,
    { settleDelayMs: 25 }
  );
  try {
    dom.window.document.getElementById('go').dispatchEvent(new dom.window.MouseEvent('click', { bubbles: true }));
    assert.deepEqual(signals, [{ kind: 'submit', username: 'spa@example.com', password: 'spa-secret' }]);
    dom.window.document.getElementById('card').remove();
    await new Promise((resolve) => setTimeout(resolve, 60));
    assert.deepEqual(signals, [
      { kind: 'submit', username: 'spa@example.com', password: 'spa-secret' },
      { kind: 'settled' },
    ]);
  } finally {
    cleanup();
  }
});
