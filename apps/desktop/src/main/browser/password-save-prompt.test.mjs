import assert from 'node:assert/strict';
import { EventEmitter } from 'node:events';
import { mkdtempSync, rmSync } from 'node:fs';
import { registerHooks } from 'node:module';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';

registerHooks({
  resolve(specifier, context, next) {
    return specifier === 'electron'
      ? {
          url: 'data:text/javascript,export const app={getPath:()=>""};export const safeStorage={isEncryptionAvailable:()=>true};',
          shortCircuit: true,
        }
      : next(specifier, context);
  },
});

const { CredentialVault } = await import('./credential-vault.ts');
const {
  createBrowserPasswordSavePrompts,
  installBrowserPasswordSaveIpc,
  parseBrowserLoginSignal,
} = await import('./password-save-prompt.ts');
const {
  BROWSER_PAGE_LOGIN_CHANNEL,
  MAX_LOGIN_PASSWORD_CHARS,
  MAX_LOGIN_USERNAME_CHARS,
} = await import('../../preload/browser-login-capture.ts');

function fakeVault() {
  const dir = mkdtempSync(join(tmpdir(), 'easyhub-pw-prompt-'));
  const vault = new CredentialVault({
    userDataDirectory: dir,
    seal: (text) => Buffer.from(text, 'utf8'),
    unseal: (buf) => buf.toString('utf8'),
  });
  return {
    vault,
    cleanup: () => rmSync(dir, { recursive: true, force: true }),
  };
}

function fakeGuest(url, session = {}) {
  const emitter = new EventEmitter();
  let currentUrl = url;
  let destroyed = false;
  const mainFrame = {
    get url() {
      return currentUrl;
    },
  };
  return {
    session,
    mainFrame,
    on: (event, listener) => emitter.on(event, listener),
    once: (event, listener) => emitter.once(event, listener),
    getURL: () => currentUrl,
    isDestroyed: () => destroyed,
    navigate(nextUrl, status = 200) {
      currentUrl = nextUrl;
      emitter.emit('did-navigate', {}, nextUrl, status);
    },
    navigateInPage(nextUrl, isMainFrame = true) {
      if (isMainFrame) currentUrl = nextUrl;
      emitter.emit('did-navigate-in-page', {}, nextUrl, isMainFrame);
    },
    destroy() {
      destroyed = true;
      emitter.emit('destroyed');
    },
  };
}

const flush = () => new Promise((resolve) => setTimeout(resolve, 15));

test('offers to save a new HTTPS sign-in after navigation and seals it to the vault on accept', async () => {
  const { vault, cleanup } = fakeVault();
  try {
    const prompts = createBrowserPasswordSavePrompts({ vault });
    const guest = fakeGuest('https://app.example.com/login');
    prompts.watch(guest);

    prompts.capture(guest, guest.mainFrame, {
      kind: 'submit',
      username: 'alice@example.com',
      password: 'correct-horse-battery',
    });
    assert.equal(prompts.pending(guest), undefined, 'not offered before navigation commits');

    guest.navigate('https://app.example.com/dashboard', 200);
    await flush();

    const offered = prompts.pending(guest);
    assert.ok(offered, 'prompt offered after successful navigation');
    assert.equal(offered.origin, 'https://app.example.com');
    assert.equal(offered.username, 'alice@example.com');
    assert.equal(offered.update, false);
    assert.equal('password' in offered, false, 'password must never leave main');

    const accepted = await prompts.answer(guest, offered.id, true);
    assert.equal(accepted, true);
    assert.equal(prompts.pending(guest), undefined);

    const saved = await vault.list();
    assert.equal(saved.length, 1);
    assert.equal(saved[0].origin, 'https://app.example.com');
    assert.equal(saved[0].username, 'alice@example.com');
    assert.equal(saved[0].source, 'browser');
    assert.equal(await vault.matchLogin('https://app.example.com', 'alice@example.com', 'correct-horse-battery'), 'same');
  } finally {
    cleanup();
  }
});

test('skips prompt when vault already holds the exact same password and offers update when password changed', async () => {
  const { vault, cleanup } = fakeVault();
  try {
    await vault.upsert({
      origin: 'https://app.example.com',
      username: 'alice@example.com',
      password: 'old-password',
      source: 'manual',
    });
    const prompts = createBrowserPasswordSavePrompts({ vault });
    const guest = fakeGuest('https://app.example.com/login');
    prompts.watch(guest);

    // Same password -> no prompt.
    prompts.capture(guest, guest.mainFrame, {
      kind: 'submit',
      username: 'alice@example.com',
      password: 'old-password',
    });
    guest.navigate('https://app.example.com/home', 200);
    await flush();
    assert.equal(prompts.pending(guest), undefined);

    // Changed password -> update prompt.
    prompts.capture(guest, guest.mainFrame, {
      kind: 'submit',
      username: 'alice@example.com',
      password: 'new-password',
    });
    guest.navigate('https://app.example.com/home', 200);
    await flush();
    const offered = prompts.pending(guest);
    assert.ok(offered);
    assert.equal(offered.update, true);

    assert.equal(await prompts.answer(guest, offered.id, true), true);
    assert.equal(await vault.matchLogin('https://app.example.com', 'alice@example.com', 'new-password'), 'same');
    assert.equal((await vault.list())[0].source, 'browser');
  } finally {
    cleanup();
  }
});

test('supports two-step sign-in, SPA in-page navigation, and SPA modal settle', async () => {
  const { vault, cleanup } = fakeVault();
  try {
    const prompts = createBrowserPasswordSavePrompts({ vault });
    const guest = fakeGuest('https://accounts.example.com/step1');
    prompts.watch(guest);

    prompts.capture(guest, guest.mainFrame, { kind: 'username', username: 'two@example.com' });
    guest.navigate('https://accounts.example.com/step2', 200);
    prompts.capture(guest, guest.mainFrame, { kind: 'submit', username: '', password: 'step2-secret' });
    guest.navigateInPage('https://accounts.example.com/inbox', true);
    await flush();

    const first = prompts.pending(guest);
    assert.ok(first);
    assert.equal(first.username, 'two@example.com');
    assert.equal(await prompts.answer(guest, first.id, false), true);

    // SPA modal login without URL change (settled signal).
    prompts.capture(guest, guest.mainFrame, { kind: 'submit', username: 'modal@example.com', password: 'modal-secret' });
    prompts.capture(guest, guest.mainFrame, { kind: 'settled' });
    await flush();
    const second = prompts.pending(guest);
    assert.ok(second);
    assert.equal(second.username, 'modal@example.com');
  } finally {
    cleanup();
  }
});

test('drops candidate on HTTP 4xx/5xx, non-HTTPS, subframe, agent-driven page, or Never for this site', async () => {
  const { vault, cleanup } = fakeVault();
  try {
    let agentDriven = false;
    const prompts = createBrowserPasswordSavePrompts({
      vault,
      isAgentControlled: () => agentDriven,
    });

    // HTTP 401 failed login -> dropped.
    const g1 = fakeGuest('https://app.example.com/login');
    prompts.watch(g1);
    prompts.capture(g1, g1.mainFrame, { kind: 'submit', username: 'a', password: 'bad' });
    g1.navigate('https://app.example.com/login', 401);
    await flush();
    assert.equal(prompts.pending(g1), undefined);

    // Non-HTTPS -> ignored.
    const httpGuest = fakeGuest('http://insecure.example.com/login');
    prompts.watch(httpGuest);
    prompts.capture(httpGuest, httpGuest.mainFrame, { kind: 'submit', username: 'a', password: 'p' });
    httpGuest.navigate('http://insecure.example.com/home', 200);
    await flush();
    assert.equal(prompts.pending(httpGuest), undefined);

    // Cross-origin subframe -> rejected.
    prompts.capture(g1, { url: 'https://evil.example.com/iframe' }, { kind: 'submit', username: 'a', password: 'p' });
    g1.navigate('https://app.example.com/home', 200);
    await flush();
    assert.equal(prompts.pending(g1), undefined);

    // Agent-controlled page -> ignored.
    agentDriven = true;
    prompts.capture(g1, g1.mainFrame, { kind: 'submit', username: 'a', password: 'p' });
    g1.navigate('https://app.example.com/home', 200);
    await flush();
    assert.equal(prompts.pending(g1), undefined);
    agentDriven = false;

    // Never for this site -> suppresses future prompts for that origin only.
    prompts.capture(g1, g1.mainFrame, { kind: 'submit', username: 'a', password: 'p' });
    g1.navigate('https://app.example.com/home', 200);
    await flush();
    const offered = prompts.pending(g1);
    assert.ok(offered);
    assert.equal(await prompts.answer(g1, offered.id, false, 'site'), true);

    prompts.capture(g1, g1.mainFrame, { kind: 'submit', username: 'a', password: 'p2' });
    g1.navigate('https://app.example.com/home', 200);
    await flush();
    assert.equal(prompts.pending(g1), undefined, 'origin is muted after Never for this site');

    // Other origin still prompts.
    const g2 = fakeGuest('https://other.example.com/login');
    prompts.watch(g2);
    prompts.capture(g2, g2.mainFrame, { kind: 'submit', username: 'b', password: 'p3' });
    g2.navigate('https://other.example.com/home', 200);
    await flush();
    assert.ok(prompts.pending(g2));

    // Navigating away to a different origin clears active prompt.
    g2.navigate('https://third.example.com/', 200);
    assert.equal(prompts.pending(g2), undefined);
  } finally {
    cleanup();
  }
});

test('fail-closed validation rejects malformed/oversized signals and non-partition IPC senders', () => {
  assert.equal(parseBrowserLoginSignal(null), null);
  assert.equal(parseBrowserLoginSignal({ kind: 'unknown' }), null);
  assert.equal(parseBrowserLoginSignal({ kind: 'submit', username: 'a\u0000b', password: 'p' }), null);
  assert.equal(parseBrowserLoginSignal({ kind: 'submit', username: 'a'.repeat(MAX_LOGIN_USERNAME_CHARS + 1), password: 'p' }), null);
  assert.equal(parseBrowserLoginSignal({ kind: 'submit', username: 'a', password: 'p'.repeat(MAX_LOGIN_PASSWORD_CHARS + 1) }), null);
  assert.equal(parseBrowserLoginSignal({ kind: 'submit', username: 'a', password: '' }), null);

  const ipc = new EventEmitter();
  const browserPartition = { id: 'browser' };
  const appPartition = { id: 'app' };
  const received = [];
  const uninstall = installBrowserPasswordSaveIpc(ipc, browserPartition, (guest, frame, payload) => {
    received.push([guest, frame, payload]);
  });
  const shellSender = fakeGuest('https://app.example.com', appPartition);
  const browserSender = fakeGuest('https://app.example.com', browserPartition);
  ipc.emit(BROWSER_PAGE_LOGIN_CHANNEL, { sender: shellSender, senderFrame: shellSender.mainFrame }, { kind: 'settled' });
  ipc.emit(BROWSER_PAGE_LOGIN_CHANNEL, { sender: browserSender, senderFrame: browserSender.mainFrame }, { kind: 'settled' });
  assert.equal(received.length, 1);
  assert.equal(received[0][0], browserSender);
  uninstall();
});
