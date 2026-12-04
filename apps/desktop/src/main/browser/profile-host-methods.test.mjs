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

test('a CSV import returns the importer result and logs a refused file without its path', async () => {
  const seen = [];
  const ok = methods({
    importPasswordsCsv: async (path) => {
      seen.push(path);
      return { imported: 3, failed: 1 };
    },
  });
  assert.deepEqual(await ok.host.browserPasswordCsvImport('/tmp/Chrome Passwords.csv'), { imported: 3, failed: 1 });
  assert.deepEqual(seen, ['/tmp/Chrome Passwords.csv']);
  assert.deepEqual(ok.logged, []);

  const refused = methods({
    importPasswordsCsv: async () => {
      throw new Error('The file ends inside a quoted field.');
    },
  });
  await assert.rejects(refused.host.browserPasswordCsvImport('/tmp/secret-name.csv'), /quoted field/);
  assert.deepEqual(refused.logged, [
    { event: 'browser-password-csv-import-failed', error: 'The file ends inside a quoted field.' },
  ]);
});
