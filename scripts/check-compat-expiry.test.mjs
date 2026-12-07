import assert from 'node:assert/strict';
import path from 'node:path';
import { describe, it } from 'node:test';
import { fileURLToPath } from 'node:url';
import {
  isValidCalendarDate,
  parseCompatCommentLine,
  scanRepository,
  scanText,
} from './check-compat-expiry.mjs';

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');

describe('check-compat-expiry', () => {
  it('validates Gregorian calendar dates including leap years', () => {
    assert.equal(isValidCalendarDate('2027-06-30'), true);
    assert.equal(isValidCalendarDate('2028-02-29'), true);
    assert.equal(isValidCalendarDate('2027-02-29'), false);
    assert.equal(isValidCalendarDate('2026-13-01'), false);
    assert.equal(isValidCalendarDate('not-a-date'), false);
  });

  it('parses valid COMPAT comment markers and rejects malformed ones fail-closed', () => {
    const valid = parseCompatCommentLine(
      '  // COMPAT(legacy-initialize-no-required-features): added in v0.1, remove after 2027-06-30'
    );
    assert.deepEqual(valid, {
      ok: true,
      name: 'legacy-initialize-no-required-features',
      addedIn: 'v0.1',
      removeAfter: '2027-06-30',
    });

    assert.equal(parseCompatCommentLine('// regular comment'), null);
    assert.equal(parseCompatCommentLine('const s = "// COMPAT(in-string): ignored";'), null);

    const bad = parseCompatCommentLine('// COMPAT(missing-date): added in v1');
    assert.equal(bad?.ok, false);

    const badDate = parseCompatCommentLine('// COMPAT(bad-date): added in v1.0, remove after 2027-02-29');
    assert.equal(badDate?.ok, false);
  });

  it('distinguishes active and expired tags deterministically against today', () => {
    const sample = [
      '// COMPAT(still-active): added in v0.1, remove after 2027-06-30',
      '// COMPAT(already-expired): added in v0.1, remove after 2026-01-15',
      '// COMPAT(broken-tag): missing fields',
    ].join('\n');

    const res = scanText(sample, 'sample.rs', '2026-12-07');
    assert.equal(res.active.length, 1);
    assert.equal(res.active[0].name, 'still-active');
    assert.equal(res.expired.length, 1);
    assert.equal(res.expired[0].name, 'already-expired');
    assert.equal(res.malformed.length, 1);
  });

  it('finds zero malformed or expired COMPAT markers in this repository', () => {
    const res = scanRepository(ROOT, '2026-12-07');
    assert.equal(res.malformed.length, 0, `malformed COMPAT tags: ${JSON.stringify(res.malformed)}`);
    assert.equal(res.expired.length, 0, `expired COMPAT tags: ${JSON.stringify(res.expired)}`);
    assert.ok(
      res.active.some((tag) => tag.name === 'legacy-initialize-no-required-features'),
      'expected compat/mod.rs COMPAT marker to be discovered'
    );
  });
});
