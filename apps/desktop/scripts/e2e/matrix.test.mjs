import assert from 'node:assert/strict';
import { readdirSync, readFileSync } from 'node:fs';
import { join } from 'node:path';
import test from 'node:test';
import { fileURLToPath } from 'node:url';

import { GROUPS, MATRIX, ROW_IDS, rowById, rowsOfGroup } from './matrix.mjs';

const specDir = fileURLToPath(new URL('../../tests/e2e/', import.meta.url));

/** `test('[ID] title'` and `test.fixme('[ID] title'` declarations of one spec file, in file order. */
function declaredRows(specFile) {
  const source = readFileSync(join(specDir, specFile), 'utf8');
  const rows = [];
  for (const match of source.matchAll(/^test(\.fixme)?\(\s*'\[([A-Z0-9]+)\] ([^']+)'/gm)) {
    rows.push({ id: match[2], title: match[3], fixme: Boolean(match[1]) });
  }
  return rows;
}

test('the matrix has the 27 functional rows with unique ids', () => {
  assert.equal(MATRIX.length, 27);
  assert.equal(new Set(ROW_IDS).size, 27);
});

test('every row names an existing group and carries a driving pattern', () => {
  for (const row of MATRIX) {
    assert.ok(GROUPS[row.group], `${row.id}: unknown group ${row.group}`);
    assert.ok(row.pattern.length > 0, `${row.id}: empty pattern`);
    assert.ok(['migrated', 'scaffold'].includes(row.state), `${row.id}: unknown state ${row.state}`);
  }
});

test('every group file exists and every spec file in tests/e2e belongs to a group', () => {
  const files = readdirSync(specDir).filter((name) => name.endsWith('.e2e.ts'));
  assert.deepEqual(
    files.sort(),
    Object.values(GROUPS)
      .map((group) => group.spec)
      .sort()
  );
});

test('the spec files declare exactly the matrix rows of their group, with the same titles', () => {
  const byId = (left, right) => left.id.localeCompare(right.id);
  for (const [group, { spec }] of Object.entries(GROUPS)) {
    const declared = declaredRows(spec);
    const expected = rowsOfGroup(group);
    assert.deepEqual(
      declared.map(({ id, title }) => ({ id, title })).sort(byId),
      expected.map(({ id, title }) => ({ id, title })).sort(byId),
      `${spec} does not match the matrix rows of group ${group}`
    );
  }
});

test('a migrated row is a real test and a scaffolded row is a test.fixme, never the other way round', () => {
  for (const [group, { spec }] of Object.entries(GROUPS)) {
    for (const declared of declaredRows(spec)) {
      const row = rowById(declared.id);
      assert.equal(
        declared.fixme,
        row.state === 'scaffold',
        `${row.id} (${group}): state ${row.state} but fixme=${declared.fixme}`
      );
    }
  }
});

test('the migrated rows are exactly B1, A1, S1, S2, S3, W1, W2, W3, W4, C1, SW1, SW2, SW3, E1, T1, G1, GH1, GS1, SCH1, WH1, R1, BR1, CT1, O1, IMG1, SET1 and P1', () => {
  assert.deepEqual(
    MATRIX.filter((row) => row.state === 'migrated').map((row) => row.id),
    [
      'B1',
      'A1',
      'S1',
      'S2',
      'S3',
      'W1',
      'W2',
      'W3',
      'W4',
      'C1',
      'SW1',
      'SW2',
      'SW3',
      'E1',
      'T1',
      'G1',
      'GH1',
      'GS1',
      'SCH1',
      'WH1',
      'R1',
      'BR1',
      'CT1',
      'O1',
      'IMG1',
      'SET1',
      'P1',
    ]
  );
});

test('rowById ignores case and rejects an unknown id with the known ones', () => {
  assert.equal(rowById('e1').id, 'E1');
  assert.throws(() => rowById('Z9'), /unknown row id: Z9 \(known: B1, A1/);
});
