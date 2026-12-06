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
  const inFlight = new Set();
  const origMatchLogin = vault.matchLogin.bind(vault);
  vault.matchLogin = (...args) => {
    const promise = origMatchLogin(...args);
    inFlight.add(promise);
    void promise.finally(() => inFlight.delete(promise));
    return promise;
  };
  async function waitPromotions() {
    while (inFlight.size > 0) {
      await Promise.allSettled([...inFlight]);
      await Promise.resolve();
    }
    await Promise.resolve();
  }
  return {
    vault,
    waitPromotions,
    cleanup: () => rmSync(dir, { recursive: true, force: true }),
  };
}

function fakeGuest(url, session = {}) {
  const emitter = new EventEmitter();
  let currentUrl = url;
  let frameUrlOverride;
  let destroyed = false;
  const mainFrame = {
    get url() {
      return frameUrlOverride !== undefined ? frameUrlOverride : currentUrl;
    },
  };
  return {
    session,
    mainFrame,
    on: (event, listener) => emitter.on(event, listener),
    once: (event, listener) => emitter.once(event, listener),
    getURL: () => currentUrl,
    isDestroyed: () => destroyed,
    setFrameUrl(nextFrameUrl) {
      frameUrlOverride = nextFrameUrl;
    },
    setUrlWithoutNavigate(nextUrl) {
      currentUrl = nextUrl;
    },
    navigate(nextUrl, status = 200) {
      currentUrl = nextUrl;
      emitter.emit('did-navigate', {}, nextUrl, status);
    },
    navigateInPage(nextUrl, isMainFrame = true) {
      if (isMainFrame) currentUrl = nextUrl;
      emitter.emit('did-navigate-in-page', {}, nextUrl, isMainFrame);
    },
    failLoad(errorCode, isMainFrame = true) {
      emitter.emit('did-fail-load', {}, errorCode, 'ERR_FAILED', currentUrl, isMainFrame);
    },
    destroy() {
      destroyed = true;
      emitter.emit('destroyed');
    },
  };
}

test('offers to save a new HTTPS sign-in after navigation and seals it to the vault on accept', async () => {
  const { vault, waitPromotions, cleanup } = fakeVault();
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
    await waitPromotions();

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
  const { vault, waitPromotions, cleanup } = fakeVault();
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
    await waitPromotions();
    assert.equal(prompts.pending(guest), undefined);

    // Changed password -> update prompt.
    prompts.capture(guest, guest.mainFrame, {
      kind: 'submit',
      username: 'alice@example.com',
      password: 'new-password',
    });
    guest.navigate('https://app.example.com/home', 200);
    await waitPromotions();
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
  const { vault, waitPromotions, cleanup } = fakeVault();
  try {
    const prompts = createBrowserPasswordSavePrompts({ vault });
    const guest = fakeGuest('https://accounts.example.com/step1');
    prompts.watch(guest);

    prompts.capture(guest, guest.mainFrame, { kind: 'username', username: 'two@example.com' });
    guest.navigate('https://accounts.example.com/step2', 200);
    prompts.capture(guest, guest.mainFrame, { kind: 'submit', username: '', password: 'step2-secret' });
    guest.navigateInPage('https://accounts.example.com/inbox', true);
    await waitPromotions();

    const first = prompts.pending(guest);
    assert.ok(first);
    assert.equal(first.username, 'two@example.com');
    assert.equal(await prompts.answer(guest, first.id, false), true);

    // SPA modal login without URL change (settled signal).
    prompts.capture(guest, guest.mainFrame, { kind: 'submit', username: 'modal@example.com', password: 'modal-secret' });
    prompts.capture(guest, guest.mainFrame, { kind: 'settled' });
    await waitPromotions();
    const second = prompts.pending(guest);
    assert.ok(second);
    assert.equal(second.username, 'modal@example.com');
  } finally {
    cleanup();
  }
});

test('drops candidate on HTTP 4xx/5xx, non-HTTPS, subframe, agent-driven page, or Never for this site', async () => {
  const { vault, waitPromotions, cleanup } = fakeVault();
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
    await waitPromotions();
    assert.equal(prompts.pending(g1), undefined);

    // Non-HTTPS -> ignored.
    const httpGuest = fakeGuest('http://insecure.example.com/login');
    prompts.watch(httpGuest);
    prompts.capture(httpGuest, httpGuest.mainFrame, { kind: 'submit', username: 'a', password: 'p' });
    httpGuest.navigate('http://insecure.example.com/home', 200);
    await waitPromotions();
    assert.equal(prompts.pending(httpGuest), undefined);

    // Cross-origin subframe -> rejected.
    prompts.capture(g1, { url: 'https://evil.example.com/iframe' }, { kind: 'submit', username: 'a', password: 'p' });
    g1.navigate('https://app.example.com/home', 200);
    await waitPromotions();
    assert.equal(prompts.pending(g1), undefined);

    // Agent-controlled page -> ignored.
    agentDriven = true;
    prompts.capture(g1, g1.mainFrame, { kind: 'submit', username: 'a', password: 'p' });
    g1.navigate('https://app.example.com/home', 200);
    await waitPromotions();
    assert.equal(prompts.pending(g1), undefined);
    agentDriven = false;

    // Never for this site -> suppresses future prompts for that origin only.
    prompts.capture(g1, g1.mainFrame, { kind: 'submit', username: 'a', password: 'p' });
    g1.navigate('https://app.example.com/home', 200);
    await waitPromotions();
    const offered = prompts.pending(g1);
    assert.ok(offered);
    assert.equal(await prompts.answer(g1, offered.id, false, 'site'), true);

    prompts.capture(g1, g1.mainFrame, { kind: 'submit', username: 'a', password: 'p2' });
    g1.navigate('https://app.example.com/home', 200);
    await waitPromotions();
    assert.equal(prompts.pending(g1), undefined, 'origin is muted after Never for this site');

    // Other origin still prompts.
    const g2 = fakeGuest('https://other.example.com/login');
    prompts.watch(g2);
    prompts.capture(g2, g2.mainFrame, { kind: 'submit', username: 'b', password: 'p3' });
    g2.navigate('https://other.example.com/home', 200);
    await waitPromotions();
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

test('drops staged login on unrelated cross-site navigation, error query redirect, or network failure, and preserves prompt across same-site SSO subdomain redirects', async () => {
  const { vault, waitPromotions, cleanup } = fakeVault();
  try {
    const prompts = createBrowserPasswordSavePrompts({ vault });

    // Unrelated cross-site navigation drops staged candidate instead of prompting on the new site.
    const g1 = fakeGuest('https://bank.example.com/login');
    prompts.watch(g1);
    prompts.capture(g1, g1.mainFrame, { kind: 'submit', username: 'alice', password: 'pw1' });
    g1.navigate('https://news.other.org/', 200);
    await waitPromotions();
    assert.equal(prompts.pending(g1), undefined, 'must not prompt on unrelated site');

    // Redirect back to the same login path with an error query param drops staged candidate.
    const g2 = fakeGuest('https://bank.example.com/login');
    prompts.watch(g2);
    prompts.capture(g2, g2.mainFrame, { kind: 'submit', username: 'alice', password: 'wrong' });
    g2.navigate('https://bank.example.com/login?error=invalid_credentials', 200);
    await waitPromotions();
    assert.equal(prompts.pending(g2), undefined, 'must not prompt on login error redirect');

    // Main-frame network load failure drops staged candidate.
    const g3 = fakeGuest('https://bank.example.com/login');
    prompts.watch(g3);
    prompts.capture(g3, g3.mainFrame, { kind: 'submit', username: 'alice', password: 'pw3' });
    g3.failLoad(-106, true);
    g3.navigate('https://bank.example.com/home', 200);
    await waitPromotions();
    assert.equal(prompts.pending(g3), undefined, 'must not prompt after main-frame load failure');

    // Same-site subdomain SSO (accounts.example.com -> app.example.com -> app.example.com/inbox) keeps the prompt alive.
    const g4 = fakeGuest('https://accounts.example.com/signin');
    prompts.watch(g4);
    prompts.capture(g4, g4.mainFrame, { kind: 'submit', username: 'sso@example.com', password: 'sso-password' });
    g4.navigate('https://app.example.com/dashboard', 200);
    await waitPromotions();
    const ssoPrompt = prompts.pending(g4);
    assert.ok(ssoPrompt, 'same-site SSO redirect promotes prompt');
    assert.equal(ssoPrompt.origin, 'https://accounts.example.com');

    // Subsequent navigation within the landed origin keeps the prompt visible.
    g4.navigate('https://app.example.com/inbox', 200);
    assert.equal(prompts.pending(g4)?.id, ssoPrompt.id, 'prompt survives same-origin follow-up on landed app');

    // Leaving to an unrelated origin dismisses the prompt.
    g4.navigate('https://unrelated.org/', 200);
    assert.equal(prompts.pending(g4), undefined);
  } finally {
    cleanup();
  }
});

test('invalidates in-flight promote() on cross-origin navigation, error responses, load failure, or URL drift before matchLogin resolves', async () => {
  const cases = [
    {
      name: 'cross-origin did-navigate',
      interrupt: (guest) => guest.navigate('https://evil.other.org/', 200),
      expectedOffered: false,
    },
    {
      name: 'cross-origin bounce-back did-navigate',
      interrupt: (guest) => {
        guest.navigate('https://evil.other.org/', 200);
        guest.navigate('https://bank.example.com/dashboard', 200);
      },
      expectedOffered: false,
    },
    {
      name: 'same-origin HTTP 401 did-navigate',
      interrupt: (guest) => guest.navigate('https://bank.example.com/login', 401),
      expectedOffered: false,
    },
    {
      name: 'non-HTTPS did-navigate',
      interrupt: (guest) => guest.navigate('http://bank.example.com/home', 200),
      expectedOffered: false,
    },
    {
      name: 'error query return did-navigate',
      interrupt: (guest) => guest.navigate('https://bank.example.com/login?error=denied', 200),
      expectedOffered: false,
    },
    {
      name: 'main-frame did-fail-load',
      interrupt: (guest) => guest.failLoad(-106, true),
      expectedOffered: false,
    },
    {
      name: 'guest.getURL() origin drift without did-navigate',
      interrupt: (guest) => guest.setUrlWithoutNavigate('https://drifted.other.net/'),
      expectedOffered: false,
    },
    {
      name: 'benign same-origin did-navigate',
      interrupt: (guest) => guest.navigate('https://bank.example.com/settings', 200),
      expectedOffered: true,
    },
  ];

  for (const scenario of cases) {
    let releaseMatch;
    const matchCalled = new Promise((resolve) => {
      releaseMatch = resolve;
    });
    const deferred = Promise.withResolvers();
    const prompts = createBrowserPasswordSavePrompts({
      vault: {
        isWritable: () => true,
        matchLogin: () => {
          releaseMatch();
          return deferred.promise;
        },
        upsert: async () => {},
      },
    });
    const guest = fakeGuest('https://bank.example.com/login');
    prompts.watch(guest);
    prompts.capture(guest, guest.mainFrame, { kind: 'submit', username: 'alice', password: 'pw' });
    guest.navigate('https://bank.example.com/dashboard', 200);
    await matchCalled;

    scenario.interrupt(guest);
    deferred.resolve('missing');
    await deferred.promise;
    await Promise.resolve();
    await Promise.resolve();

    if (scenario.expectedOffered) {
      assert.ok(prompts.pending(guest), `${scenario.name}: prompt should still be offered`);
    } else {
      assert.equal(prompts.pending(guest), undefined, `${scenario.name}: stale prompt must be dropped`);
    }
  }
});

test('rejects capture signals when senderFrame.url is empty instead of falling back to guest.getURL()', async () => {
  const { vault, waitPromotions, cleanup } = fakeVault();
  try {
    const prompts = createBrowserPasswordSavePrompts({ vault });
    const guest = fakeGuest('https://bank.example.com/login');
    prompts.watch(guest);
    guest.setFrameUrl('');

    prompts.capture(guest, guest.mainFrame, { kind: 'submit', username: 'alice', password: 'secret' });
    guest.navigate('https://bank.example.com/dashboard', 200);
    await waitPromotions();
    assert.equal(prompts.pending(guest), undefined, 'empty senderFrame.url must fail closed');
  } finally {
    cleanup();
  }
});

test('clears stale pending prompt on a subsequent login submit even when the new login matches the vault or fails', async () => {
  const { vault, waitPromotions, cleanup } = fakeVault();
  try {
    await vault.upsert({
      origin: 'https://app.example.com',
      username: 'bob@example.com',
      password: 'bob-saved-password',
      source: 'manual',
    });
    const prompts = createBrowserPasswordSavePrompts({ vault });
    const guest = fakeGuest('https://app.example.com/login');
    prompts.watch(guest);

    prompts.capture(guest, guest.mainFrame, { kind: 'submit', username: 'alice@example.com', password: 'alice-new-password' });
    guest.navigate('https://app.example.com/dashboard', 200);
    await waitPromotions();
    assert.equal(prompts.pending(guest)?.username, 'alice@example.com');

    // User returns to login on the same origin and signs in as bob (already saved).
    guest.navigate('https://app.example.com/login', 200);
    assert.equal(prompts.pending(guest)?.username, 'alice@example.com');
    prompts.capture(guest, guest.mainFrame, { kind: 'submit', username: 'bob@example.com', password: 'bob-saved-password' });
    assert.equal(prompts.pending(guest), undefined, 'new submit must clear previous pending prompt immediately');
    guest.navigate('https://app.example.com/dashboard', 200);
    await waitPromotions();
    assert.equal(prompts.pending(guest), undefined, 'alice prompt must not linger after bob matches saved password');
  } finally {
    cleanup();
  }
});

test('ignores cross-origin settled signals and rejects cross-site or insecure explicit landedOrigin in promote()', async () => {
  let matchCalls = 0;
  const prompts = createBrowserPasswordSavePrompts({
    vault: {
      isWritable: () => true,
      matchLogin: async () => {
        matchCalls += 1;
        return 'missing';
      },
      upsert: async () => {},
    },
  });
  const guest = fakeGuest('https://bank.example.com/login');
  prompts.watch(guest);
  prompts.capture(guest, guest.mainFrame, { kind: 'submit', username: 'alice', password: 'secret' });

  // Settled signal from a different frame origin must neither query the vault nor promote staged credentials.
  guest.setFrameUrl('https://evil.other.org/modal');
  prompts.capture(guest, guest.mainFrame, { kind: 'settled' });
  await Promise.resolve();
  assert.equal(matchCalls, 0);
  assert.equal(prompts.pending(guest), undefined);

  // Direct promote() with cross-site or non-HTTPS landedOrigin must fail closed.
  await prompts.promote(guest, 'https://evil.other.org');
  assert.equal(matchCalls, 0);
  assert.equal(prompts.pending(guest), undefined);

  guest.setFrameUrl('https://bank.example.com/login');
  prompts.capture(guest, guest.mainFrame, { kind: 'submit', username: 'alice', password: 'secret' });
  await prompts.promote(guest, 'http://bank.example.com');
  assert.equal(matchCalls, 0);
  assert.equal(prompts.pending(guest), undefined);
});
