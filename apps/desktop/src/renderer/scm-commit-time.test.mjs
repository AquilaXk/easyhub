import assert from 'node:assert/strict';
import test from 'node:test';
import { formatScmCommitAbsoluteTime, formatScmCommitRelativeTime } from './scm-commit-time.ts';

const NOW = Date.parse('2026-12-29T18:00:00Z');

test('formats relative commit timestamps across scales in English and Korean', () => {
  assert.equal(
    formatScmCommitRelativeTime('2026-12-29T17:59:45Z', '15 seconds ago', { locale: 'en', now: NOW }),
    'now'
  );
  assert.equal(
    formatScmCommitRelativeTime('2026-12-29T17:59:45Z', '15 seconds ago', { locale: 'ko', now: NOW }),
    '지금'
  );

  assert.equal(
    formatScmCommitRelativeTime('2026-12-29T17:45:00Z', '15 minutes ago', { locale: 'en', now: NOW }),
    '15 minutes ago'
  );
  assert.equal(
    formatScmCommitRelativeTime('2026-12-29T17:45:00Z', '15 minutes ago', { locale: 'ko', now: NOW }),
    '15분 전'
  );

  assert.equal(
    formatScmCommitRelativeTime('2026-12-29T15:00:00Z', '3 hours ago', { locale: 'en', now: NOW }),
    '3 hours ago'
  );
  assert.equal(
    formatScmCommitRelativeTime('2026-12-29T15:00:00Z', '3 hours ago', { locale: 'ko', now: NOW }),
    '3시간 전'
  );

  assert.equal(
    formatScmCommitRelativeTime('2026-12-28T18:00:00Z', '1 day ago', { locale: 'en', now: NOW }),
    'yesterday'
  );
  assert.equal(formatScmCommitRelativeTime('2026-12-28T18:00:00Z', '1 day ago', { locale: 'ko', now: NOW }), '어제');

  assert.equal(
    formatScmCommitRelativeTime('2026-12-15T18:00:00Z', '2 weeks ago', { locale: 'ko', now: NOW }),
    '2주 전'
  );
  assert.equal(
    formatScmCommitRelativeTime('2026-10-29T18:00:00Z', '2 months ago', { locale: 'ko', now: NOW }),
    '2개월 전'
  );
  assert.equal(
    formatScmCommitRelativeTime('2024-12-29T18:00:00Z', '2 years ago', { locale: 'ko', now: NOW }),
    '2년 전'
  );
});

test('formats relative timestamps in additional locales and handles future skew or invalid dates', () => {
  assert.equal(
    formatScmCommitRelativeTime('2026-12-29T16:00:00Z', '2 hours ago', { locale: 'ja', now: NOW }),
    '2 時間前'
  );
  assert.equal(
    formatScmCommitRelativeTime('2026-12-29T16:00:00Z', '2 hours ago', { locale: 'de', now: NOW }),
    'vor 2 Stunden'
  );
  assert.equal(
    formatScmCommitRelativeTime('2026-12-29T18:10:00Z', 'in 10 minutes', { locale: 'en', now: NOW }),
    'in 10 minutes'
  );
  assert.equal(formatScmCommitRelativeTime(undefined, '  3 days ago  ', { locale: 'ko', now: NOW }), '3 days ago');
  assert.equal(formatScmCommitRelativeTime('not-a-date', '3 days ago', { locale: 'ko', now: NOW }), '3 days ago');
});

test('formats localized absolute commit timestamps and rejects invalid inputs cleanly', () => {
  const enText = formatScmCommitAbsoluteTime('2026-12-29T18:00:00Z', { locale: 'en', hourCycle: 'h23' });
  const koText = formatScmCommitAbsoluteTime('2026-12-29T18:00:00Z', { locale: 'ko', hourCycle: 'h23' });
  assert.match(enText, /2026/);
  assert.match(koText, /2026/);
  assert.notEqual(enText, koText);
  assert.equal(formatScmCommitAbsoluteTime('', { locale: 'en' }), '');
  assert.equal(formatScmCommitAbsoluteTime('invalid', { locale: 'en' }), '');
});
