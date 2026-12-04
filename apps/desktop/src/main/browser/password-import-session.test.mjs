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
          url:
            'data:text/javascript,export const app={getPath:()=>"",isPackaged:false};' +
            'export const safeStorage={isEncryptionAvailable:()=>true,' +
            'encryptString:(s)=>Buffer.from(s,"utf8").reverse(),' +
            'decryptString:(b)=>Buffer.from(b).reverse().toString("utf8")};',
          shortCircuit: true,
        }
      : next(specifier, context);
  },
});
const { CredentialVault } = await import('./credential-vault.ts');
const { PasswordImportSession } = await import('./password-import-session.ts');

// The vault file is sealed whole; read a password back the way the vault itself does.
const readPassword = (root, id) =>
  JSON.parse(unseal(readFileSync(join(root, 'browser-password-vault.bin')))).credentials.find(
    (login) => login.id === id
  )?.password;

const seal = (text) => Buffer.from(text, 'utf8').reverse();
const unseal = (buffer) => Buffer.from(buffer).reverse().toString('utf8');

function setup(t) {
  const root = mkdtempSync(join(tmpdir(), 'easyhub-import-session-'));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const vault = new CredentialVault({ userDataDirectory: root, seal, unseal });
  const session = new PasswordImportSession({ vault, seal, unseal });
  const entry = (host, username, password, extra = {}) => ({ url: `https://${host}/`, username, password, ...extra });
  const rows = async () =>
    (await vault.list()).map((row) => [row.origin.replace('https://', ''), row.username, row.source]).sort();
  const passwordOf = async (host, username) => {
    const [login] = (await vault.list()).filter((row) => row.origin === `https://${host}` && row.username === username);
    return login && readPassword(root, login.id);
  };
  return { root, vault, session, entry, rows, passwordOf };
}

test('new logins are added, identical ones are counted and left alone', async (t) => {
  const { session, entry, rows, vault } = setup(t);
  assert.deepEqual(await session.apply('chrome', [entry('a.test', 'alice', 'pw-1'), entry('b.test', 'bob', 'pw-2')]), {
    added: 2,
    unchanged: 0,
    conflicts: 0,
  });
  const before = await vault.list();
  assert.deepEqual(await session.apply('csv', [entry('a.test', 'alice', 'pw-1'), entry('c.test', 'cy', 'pw-3')]), {
    added: 1,
    unchanged: 1,
    conflicts: 0,
  });
  assert.deepEqual(await rows(), [
    ['a.test', 'alice', 'chrome'],
    ['b.test', 'bob', 'chrome'],
    ['c.test', 'cy', 'csv'],
  ]);
  assert.equal(
    (await vault.list()).find((row) => row.username === 'alice').source,
    before.find((row) => row.username === 'alice').source
  );
});

test('a different password for the same site and username waits, and is untouched until answered', async (t) => {
  const { session, entry, passwordOf } = setup(t);
  await session.apply('chrome', [entry('a.test', 'alice', 'old-pw')]);
  const step = await session.apply('csv', [entry('a.test', 'alice', 'new-pw'), entry('b.test', 'bob', 'pw-b')]);
  assert.deepEqual(step, { added: 1, unchanged: 0, conflicts: 1 });
  assert.equal(session.conflictCount, 1);
  assert.equal(await passwordOf('a.test', 'alice'), 'old-pw');
});

test('skipping the conflicts keeps every stored password', async (t) => {
  const { session, entry, passwordOf } = setup(t);
  await session.apply('chrome', [entry('a.test', 'alice', 'old-pw')]);
  await session.apply('csv', [entry('a.test', 'alice', 'new-pw')]);
  assert.equal(await session.resolveConflicts(false), 0);
  assert.equal(session.conflictCount, 0);
  assert.equal(await passwordOf('a.test', 'alice'), 'old-pw');
  assert.equal(session.canUndo, true, 'the first step is still undoable');
});

test('overwriting replaces the password and undo restores exactly the previous login', async (t) => {
  const { session, entry, passwordOf, rows, vault } = setup(t);
  await vault.upsert({
    origin: 'https://a.test',
    username: 'alice',
    password: 'old-pw',
    source: 'manual',
    totpSecret: 'JBSWY3DPEHPK3PXP',
  });
  await session.apply('csv', [
    entry('a.test', 'alice', 'new-pw', { note: 'from csv' }),
    entry('b.test', 'bob', 'pw-b'),
  ]);
  assert.equal(await session.resolveConflicts(true), 1);
  assert.equal(await passwordOf('a.test', 'alice'), 'new-pw');
  assert.deepEqual(await rows(), [
    ['a.test', 'alice', 'csv'],
    ['b.test', 'bob', 'csv'],
  ]);
  assert.deepEqual(await session.undo(), { removed: 1, restored: 1 });
  assert.equal(await passwordOf('a.test', 'alice'), 'old-pw');
  assert.deepEqual(await rows(), [['a.test', 'alice', 'manual']], 'bob is gone, alice is a manual login again');
  assert.equal(session.canUndo, false);
});

test("undo takes back only this dialog's imports and leaves other logins and later edits to them", async (t) => {
  const { session, entry, rows, vault } = setup(t);
  await vault.upsert({ origin: 'https://keep.test', username: 'kim', password: 'keep-pw', source: 'manual' });
  await session.apply('chrome', [entry('a.test', 'alice', 'pw-a'), entry('b.test', 'bob', 'pw-b')]);
  // A login the person deleted by hand after the import is not brought back, and undo does not fail.
  const [bob] = (await vault.list()).filter((row) => row.username === 'bob');
  await vault.remove(bob.id);
  assert.deepEqual(await session.undo(), { removed: 1, restored: 0 });
  assert.deepEqual(await rows(), [['keep.test', 'kim', 'manual']]);
});

test('an overwritten login that was deleted before undo stays deleted', async (t) => {
  const { session, entry, rows, vault } = setup(t);
  await vault.upsert({ origin: 'https://a.test', username: 'alice', password: 'old-pw', source: 'manual' });
  await session.apply('csv', [entry('a.test', 'alice', 'new-pw')]);
  await session.resolveConflicts(true);
  const [alice] = await vault.list();
  await vault.remove(alice.id);
  assert.deepEqual(await session.undo(), { removed: 0, restored: 0 });
  assert.deepEqual(await rows(), []);
});

test('nothing waiting or undoable is held as plaintext, and closing clears it', async (t) => {
  const { session, entry, vault } = setup(t);
  await vault.upsert({ origin: 'https://a.test', username: 'alice', password: 'old-pw', source: 'manual' });
  await session.apply('csv', [entry('a.test', 'alice', 'waiting-pw')]);
  await session.resolveConflicts(true);
  await session.apply('csv', [entry('a.test', 'alice', 'second-waiting-pw')]);
  const held = [...session.overwritten.values(), ...session.pending.map((item) => item.sealed)];
  assert.equal(held.length, 2);
  // The stand-in seal only reverses the bytes, so a plaintext password would read straight through.
  for (const buffer of held) {
    for (const secret of ['old-pw', 'waiting-pw', 'second-waiting-pw'])
      assert.ok(!buffer.toString('utf8').includes(secret));
  }
  session.dispose();
  assert.equal(session.conflictCount, 0);
  assert.equal(session.canUndo, false);
  assert.deepEqual(await session.undo(), { removed: 0, restored: 0 });
});

test('the later of two rows for one login wins, and a bad authenticator key does not fail the import', async (t) => {
  const { session, entry, passwordOf } = setup(t);
  const step = await session.apply('csv', [
    entry('a.test', 'alice', 'first'),
    entry('a.test', 'alice', 'second', { totpSecret: 'not-a-valid-key!!' }),
  ]);
  assert.deepEqual(step, { added: 1, unchanged: 0, conflicts: 0 });
  assert.equal(await passwordOf('a.test', 'alice'), 'second');
});

test('a login overwritten twice in one dialog goes back to its original password, not the first overwrite', async (t) => {
  const { session, entry, passwordOf, vault } = setup(t);
  await vault.upsert({ origin: 'https://a.test', username: 'alice', password: 'P0', source: 'manual' });
  for (const next of ['P1', 'P2']) {
    await session.apply('csv', [entry('a.test', 'alice', next)]);
    assert.equal(await session.resolveConflicts(true), 1);
  }
  assert.equal(await passwordOf('a.test', 'alice'), 'P2');
  assert.deepEqual(await session.undo(), { removed: 0, restored: 1 });
  assert.equal(await passwordOf('a.test', 'alice'), 'P0');
});

test('the direct read and the CSV conflicting on one login still undo to the original', async (t) => {
  const { session, entry, passwordOf, vault } = setup(t);
  await vault.upsert({ origin: 'https://a.test', username: 'alice', password: 'P0', source: 'manual' });
  await session.apply('chrome', [entry('a.test', 'alice', 'P1')]);
  await session.apply('csv', [entry('a.test', 'alice', 'P2')]);
  assert.equal(session.conflictCount, 2);
  assert.equal(await session.resolveConflicts(true), 2);
  assert.deepEqual(await session.undo(), { removed: 0, restored: 1 });
  assert.equal(await passwordOf('a.test', 'alice'), 'P0');
});

test('a login added and then overwritten in the same dialog is removed by undo', async (t) => {
  const { session, entry, rows } = setup(t);
  await session.apply('chrome', [entry('a.test', 'alice', 'P1'), entry('keep.test', 'kim', 'pw-k')]);
  await session.apply('csv', [entry('a.test', 'alice', 'P2')]);
  assert.equal(await session.resolveConflicts(true), 1);
  assert.deepEqual(await session.undo(), { removed: 2, restored: 0 });
  assert.deepEqual(await rows(), []);
});

test('a failed overwrite keeps every waiting login for another try and drops none of them', async (t) => {
  const { root, entry, passwordOf, vault } = setup(t);
  let failures = 1;
  const flaky = {
    mergeImportTracked: async (source, entries, overwrite) => {
      if (overwrite && failures-- > 0) throw new Error('vault busy');
      return vault.mergeImportTracked(source, entries, overwrite);
    },
    revertImport: (...args) => vault.revertImport(...args),
  };
  const session = new PasswordImportSession({ vault: flaky, seal, unseal });
  void root;
  await vault.upsert({ origin: 'https://a.test', username: 'alice', password: 'old-a', source: 'manual' });
  await vault.upsert({ origin: 'https://b.test', username: 'bob', password: 'old-b', source: 'manual' });
  await session.apply('chrome', [entry('a.test', 'alice', 'new-a')]);
  await session.apply('csv', [entry('b.test', 'bob', 'new-b')]);
  await assert.rejects(session.resolveConflicts(true), /vault busy/);
  assert.equal(session.conflictCount, 2, 'both sources still wait');
  assert.equal(await session.resolveConflicts(true), 2);
  assert.equal(await passwordOf('a.test', 'alice'), 'new-a');
  assert.equal(await passwordOf('b.test', 'bob'), 'new-b');
  assert.deepEqual(await session.undo(), { removed: 0, restored: 2 });
});

test('closing while an import is still running leaves the session holding nothing', async (t) => {
  const { entry, vault } = setup(t);
  let release;
  const gate = new Promise((resolve) => {
    release = resolve;
  });
  const issued = [];
  let hold = false;
  const slow = {
    mergeImportTracked: async (source, entries, overwrite) => {
      const outcome = await vault.mergeImportTracked(source, entries, overwrite);
      if (hold) await gate;
      for (const item of outcome.overwritten) issued.push(item.previous);
      return outcome;
    },
    revertImport: (...args) => vault.revertImport(...args),
  };
  const session = new PasswordImportSession({ vault: slow, seal, unseal });
  await vault.upsert({ origin: 'https://a.test', username: 'alice', password: 'old-a', source: 'manual' });
  await session.apply('csv', [entry('a.test', 'alice', 'new-a')]);
  hold = true;
  const resolving = session.resolveConflicts(true);
  const applying = session.apply('csv', [entry('b.test', 'bob', 'pw-b'), entry('a.test', 'alice', 'newer-a')]);
  session.dispose();
  release();
  await resolving;
  await applying;
  assert.equal(session.canUndo, false);
  assert.equal(session.conflictCount, 0);
  assert.ok(
    issued.every((buffer) => buffer.every((byte) => byte === 0)),
    'late previous values were zeroed'
  );
  assert.deepEqual(await session.undo(), { removed: 0, restored: 0 });
});
