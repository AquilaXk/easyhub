import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import i18n from './i18n.ts';
import {
  extractCodedErrorCode,
  formatCodedErrorMessage,
  SUPPORTED_CODED_ERROR_CODES,
  translateCodedError,
} from './coded-error-i18n.ts';

const koCatalog = JSON.parse(readFileSync(new URL('./locales/ko.json', import.meta.url), 'utf8'));
i18n.addResourceBundle('ko', 'translation', koCatalog);

test('extracts structured codes from Error objects, envelopes, causes, and message tokens', () => {
  assert.equal(extractCodedErrorCode(Object.assign(new Error('write failed'), { code: 'ENOSPC' })), 'ENOSPC');
  assert.equal(extractCodedErrorCode({ errorCode: 'quota_exhausted', message: '429' }), 'QUOTA_EXHAUSTED');
  assert.equal(extractCodedErrorCode({ noticeCode: 'USER_INTERACTED' }), 'USER_INTERACTED');
  assert.equal(
    extractCodedErrorCode(new Error('wrapper', { cause: Object.assign(new Error('denied'), { code: 'EACCES' }) })),
    'EACCES'
  );
  assert.equal(extractCodedErrorCode('[MCP_SPAWN_FAILED] spawn uvx ENOENT'), 'MCP_SPAWN_FAILED');
  assert.equal(extractCodedErrorCode('Document error (HWP_ENCRYPTED) while reading stream'), 'HWP_ENCRYPTED');
  assert.equal(extractCodedErrorCode('Error: FORBIDDEN_FORCE_PUSH: main is protected'), 'FORBIDDEN_FORCE_PUSH');
  assert.equal(extractCodedErrorCode('Unknown error [NOT_A_REGISTERED_CODE]'), null);
  assert.equal(extractCodedErrorCode(null), null);
});

test('translates key backend codes in English and Korean while preserving scrubbed raw details', async (t) => {
  t.after(async () => {
    await i18n.changeLanguage('en');
  });

  const requiredCodes = [
    'ENOSPC',
    'EDQUOT',
    'QUOTA_EXHAUSTED',
    'AUTH_REQUIRED',
    'FORBIDDEN_FORCE_PUSH',
    'APPROVAL_DENIED',
    'MCP_SPAWN_FAILED',
    'HWP_ENCRYPTED',
    'STALE_REF',
    'USER_INTERACTED',
  ];

  await i18n.changeLanguage('en');
  for (const code of requiredCodes) {
    assert.ok(SUPPORTED_CODED_ERROR_CODES.includes(code), `missing support for ${code}`);
    const enResult = translateCodedError({
      code,
      message: `Error invoking remote method 'host:run': Error: https://alice:secret@example.com/repo (${code})`,
    });
    assert.ok(enResult, `expected translation for ${code}`);
    assert.equal(enResult.code, code);
    assert.ok(enResult.summary.length > 0);
    assert.ok(enResult.recovery.length > 0);
    assert.match(enResult.rawDetails, /https:\/\/\[credentials\]@example\.com\/repo/);
    assert.doesNotMatch(enResult.rawDetails, /alice:secret/);
    assert.doesNotMatch(enResult.rawDetails, /Error invoking remote method/);
  }

  await i18n.changeLanguage('ko');
  const koDiskFull = translateCodedError(
    Object.assign(new Error('ENOSPC: no space left on device'), { code: 'ENOSPC' })
  );
  assert.ok(koDiskFull);
  assert.notEqual(koDiskFull.summary, 'Disk space is full.');
  assert.match(koDiskFull.rawDetails, /no space left on device/);

  const koPaused = translateCodedError({ noticeCode: 'USER_INTERACTED', details: 'Pointer clicked at (120, 40)' });
  assert.ok(koPaused);
  assert.equal(koPaused.severity, 'info');
  assert.notEqual(koPaused.summary, 'Automation paused because you took control.');
  assert.equal(koPaused.rawDetails, 'Pointer clicked at (120, 40)');
});

test('falls back cleanly for unrecognized failures while retaining diagnostic text', async (t) => {
  t.after(async () => {
    await i18n.changeLanguage('en');
  });
  await i18n.changeLanguage('en');

  const raw = formatCodedErrorMessage(new Error('Unexpected socket reset'));
  assert.equal(raw.code, null);
  assert.equal(raw.summary, 'Unexpected socket reset');
  assert.equal(raw.rawDetails, 'Unexpected socket reset');
  assert.equal(raw.severity, 'error');

  const withFallback = formatCodedErrorMessage(new Error('raw stack detail'), 'Operation failed.');
  assert.equal(withFallback.code, null);
  assert.equal(withFallback.summary, 'Operation failed.');
  assert.equal(withFallback.rawDetails, 'raw stack detail');
});
