import assert from 'node:assert/strict';
import test from 'node:test';

import { createBrowserProfileHostMethods } from './profile-host-methods.ts';

function methods(profileImporter) {
  const logged = [];
  const host = createBrowserProfileHostMethods({
    profileImporter,
    sendToRenderer: () => {},
    onDiagnostic: (event, data) => logged.push({ event, ...data }),
  });
  return { host, logged };
}

const REQUEST = {
  jobId: 'job-12345678',
  sourceId: 'chrome',
  profileId: 'Default',
  items: ['passwords', 'history'],
  administratorApproved: true,
};

test('each failed import kind and a refused import are written to the diagnostics log', async () => {
  const partial = methods({
    importProfile: async () => ({
      jobId: REQUEST.jobId,
      counts: { passwords: 0, history: 40 },
      errors: { passwords: "Windows could not unlock Chrome's saved key for this account." },
    }),
  });
  await partial.host.browserImport(REQUEST);
  assert.deepEqual(partial.logged, [
    {
      event: 'browser-import-item-failed',
      item: 'passwords',
      count: 0,
      error: "Windows could not unlock Chrome's saved key for this account.",
    },
  ]);

  const refused = methods({
    importProfile: async () => {
      throw new Error('Browser close request failed.');
    },
  });
  await assert.rejects(refused.host.browserImport(REQUEST), /Browser close request failed/);
  assert.deepEqual(refused.logged, [
    { event: 'browser-import-failed', items: REQUEST.items, error: 'Browser close request failed.' },
  ]);
});

test('a password import step returns the importer result and logs a refused one by step, without a path', async () => {
  const seen = [];
  const chooseFile = async () => '/tmp/Chrome Passwords.csv';
  const ok = methods({
    passwordImport: async (command, choose) => {
      seen.push([command, choose === chooseFile]);
      return { file: null };
    },
  });
  assert.deepEqual(await ok.host.browserPasswordImport({ kind: 'pick-file' }, chooseFile), { file: null });
  assert.deepEqual(seen, [[{ kind: 'pick-file' }, true]]);
  assert.deepEqual(ok.logged, []);

  const refused = methods({
    passwordImport: async () => {
      throw new Error('The file ends inside a quoted field.');
    },
  });
  await assert.rejects(
    refused.host.browserPasswordImport({ kind: 'import-file', token: 'a'.repeat(32), deleteAfter: true }, chooseFile),
    /quoted field/
  );
  assert.deepEqual(refused.logged, [
    { event: 'browser-password-import-failed', step: 'import-file', error: 'The file ends inside a quoted field.' },
  ]);
});
