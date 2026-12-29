import assert from 'node:assert/strict';
import { mkdtempSync, readFileSync, rmSync } from 'node:fs';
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

const { originMatchesWithWww, isExactSecureOrigin, canonicalWwwHost } = await import('./secure-origin.ts');
const { CredentialVault, VAULT_FILE_NAME } = await import('./credential-vault.ts');
const { sanitizeBrowserRequestHeaders, browserPartitionUserAgent } = await import('./user-agent.ts');
const { isLikelyLoginPageUrl, reloadOpenLoginPagesAfterImport } = await import('./login-takeover.ts');
const { storedCredentialFill } = await import('./host-agent.ts');
const { BrowserNetworkLedger } = await import('./network.ts');

const seal = (plaintext) => Buffer.from(plaintext, 'utf8').reverse();
const unseal = (sealed) => Buffer.from(sealed).reverse().toString('utf8');

test('originMatchesWithWww matches example.com <-> www.example.com and rejects unsafe variants', () => {
  assert.equal(originMatchesWithWww('https://example.com', 'https://www.example.com'), true);
  assert.equal(originMatchesWithWww('https://www.example.com/login', 'https://example.com/signin'), true);
  assert.equal(originMatchesWithWww('https://example.com:8443', 'https://www.example.com:8443'), true);
  assert.equal(isExactSecureOrigin('https://example.com', 'https://example.com/path'), true);
  assert.equal(isExactSecureOrigin('https://example.com', 'https://www.example.com'), false);
  // Reject port mismatch, HTTP, non-www subdomains, double www, and bare TLD.
  assert.equal(originMatchesWithWww('https://example.com:8443', 'https://www.example.com'), false);
  assert.equal(originMatchesWithWww('http://example.com', 'https://www.example.com'), false);
  assert.equal(originMatchesWithWww('https://app.example.com', 'https://www.example.com'), false);
  assert.equal(originMatchesWithWww('https://www.www.example.com', 'https://example.com'), false);
  assert.equal(canonicalWwwHost('www.com'), 'www.com');
  assert.equal(originMatchesWithWww('https://www.com', 'https://com'), false);
});

test('CredentialVault matches saved logins across www. prefix variants and ranks exact origin first', async (t) => {
  const dir = mkdtempSync(join(tmpdir(), 'easyhub-www-vault-'));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const vault = new CredentialVault({ userDataDirectory: dir, seal, unseal });

  await vault.upsert({
    origin: 'https://www.shop.example',
    username: 'www-user@shop.example',
    password: 'pw-www',
    source: 'browser',
    totpSecret: 'GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ',
  });
  // Available when visiting the bare origin.
  const bareAccounts = await vault.accountsFor('https://shop.example');
  assert.equal(bareAccounts.length, 1);
  assert.equal(await vault.totpCodeFor(bareAccounts[0].id, 'https://shop.example', 59_000), '287082');
  assert.equal(await vault.matchLogin('https://shop.example', 'www-user@shop.example', 'pw-www'), 'same');

  // Adding an exact-origin login ranks it ahead of the www. variant.
  await vault.upsert({
    origin: 'https://shop.example',
    username: 'bare-user@shop.example',
    password: 'pw-bare',
    source: 'manual',
  });
  const preferred = await vault.preferredAccountsFor('https://shop.example');
  assert.equal(preferred.length, 2);
  assert.match(preferred[0].label, /^b•••r@shop\.example$/);

  // Signing out on bare origin pauses the www. variant too.
  await vault.pauseOrigin('https://shop.example');
  assert.deepEqual(await vault.accountsFor('https://www.shop.example'), []);
});

test('CSV/v10 import avoids overwriting app-saved logins (including across www. variants)', async (t) => {
  const dir = mkdtempSync(join(tmpdir(), 'easyhub-import-protect-'));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const vault = new CredentialVault({ userDataDirectory: dir, seal, unseal });

  await vault.upsert({
    origin: 'https://example.com',
    username: 'alice',
    password: 'app-saved-password',
    source: 'browser',
  });
  // Import from www.example.com with a conflicting password must NOT shadow or overwrite the app-saved login.
  const outcome = await vault.mergeImportTracked(
    'csv',
    [
      { url: 'https://www.example.com/login', username: 'alice', password: 'stale-chrome-password' },
      { url: 'https://other.example/login', username: 'bob', password: 'new-password' },
    ],
    true,
    { protectAppSaved: true }
  );
  assert.equal(outcome.added.length, 1);
  assert.equal(outcome.overwritten.length, 0);
  const stored = JSON.parse(unseal(readFileSync(join(dir, VAULT_FILE_NAME)))).credentials;
  assert.equal(stored.length, 2);
  const alice = stored.find((row) => row.username === 'alice');
  assert.equal(alice.password, 'app-saved-password');
  assert.equal(alice.source, 'browser');
});

test('when Auto login is disabled, storedCredentialFill prompts before using saved credentials', async () => {
  let asked = 0;
  let filled = 0;
  let allowPrompt = false;
  const guest = { getURL: () => 'https://site.example/login', isDestroyed: () => false };
  const profileImporter = {
    useCredentialByAccount: async (_url, _account, use) => {
      return await use({ username: 'alice', password: 'secret' }, 'a'.repeat(24));
    },
  };
  const fill = storedCredentialFill(
    profileImporter,
    async () => {
      filled += 1;
      return { usernameFilled: true, passwordFilled: true };
    },
    async () => {},
    {
      autoSignInEnabled: () => false,
      askSavedLogin: async () => {
        asked += 1;
        return allowPrompt;
      },
    }
  );

  await assert.rejects(fill(guest, 'alice'), /not approved: Auto login is off/);
  assert.equal(asked, 1);
  assert.equal(filled, 0);

  allowPrompt = true;
  const result = await fill(guest, 'alice');
  assert.equal(asked, 2);
  assert.equal(filled, 1);
  assert.equal(result.passwordFilled, true);
});

test('reloadOpenLoginPagesAfterImport safely reloads only unedited GET login pages', async () => {
  assert.equal(isLikelyLoginPageUrl('https://accounts.example.com/signin'), true);
  assert.equal(isLikelyLoginPageUrl('https://app.example.com/login'), true);
  assert.equal(isLikelyLoginPageUrl('https://app.example.com/dashboard'), false);
  assert.equal(isLikelyLoginPageUrl('http://app.example.com/login'), false);

  const makeGuest = (url, edited = false) => {
    const net = new BrowserNetworkLedger();
    net.requestWillBeSent({ requestId: '1', type: 'Document', request: { method: 'GET', url, headers: {} } });
    let reloads = 0;
    return {
      guest: {
        isDestroyed: () => false,
        getURL: () => url,
        reload: () => {
          reloads += 1;
        },
        executeJavaScriptInIsolatedWorld: async () => edited,
      },
      record: { userInput: false, network: net },
      reloads: () => reloads,
    };
  };

  const loginClean = makeGuest('https://site.example/login', false);
  const loginEdited = makeGuest('https://site.example/signin', true);
  const nonLogin = makeGuest('https://site.example/docs', false);
  const map = new Map([
    [loginClean.guest, loginClean.record],
    [loginEdited.guest, loginEdited.record],
    [nonLogin.guest, nonLogin.record],
  ]);

  const count = await reloadOpenLoginPagesAfterImport([loginClean.guest, loginEdited.guest, nonLogin.guest], (g) =>
    map.get(g)
  );
  assert.equal(count, 1);
  assert.equal(loginClean.reloads(), 1);
  assert.equal(loginEdited.reloads(), 0);
  assert.equal(nonLogin.reloads(), 0);
});

test('Google sign-in headers strip Electron/EasyHub tokens and X-Requested-With while keeping Chromium brands', () => {
  const ua = browserPartitionUserAgent(
    'Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) easyhub-desktop/0.2.0 Chrome/136.0.7103.49 Electron/36.0.0 Safari/537.36'
  );
  assert.doesNotMatch(ua, /easyhub|electron/i);
  assert.match(ua, /Chrome\/136\.0\.0\.0/);

  const cleaned = sanitizeBrowserRequestHeaders({
    'Sec-CH-UA': '"Chromium";v="136", "Electron";v="36", "Not.A/Brand";v="99", "EasyHub";v="0.2"',
    'X-Requested-With': 'com.easyhub.desktop',
    Accept: 'text/html',
  });
  assert.equal(cleaned['X-Requested-With'], undefined);
  assert.equal(cleaned['Sec-CH-UA'], '"Chromium";v="136", "Not.A/Brand";v="99"');
  assert.equal(cleaned.Accept, 'text/html');
});
