import assert from 'node:assert/strict';
import test from 'node:test';

import {
  createVersionedDiffHighlighter,
  DEFAULT_MAX_BYTES_TO_IGNORE_SYNTAX,
  exceedsSyntaxHighlightByteCap,
  sharedDiffHighlighter,
} from './shared-diff-lowlight.ts';

test('exceedsSyntaxHighlightByteCap enforces exact UTF-8 byte bounds across ASCII, BMP, and astral characters', () => {
  assert.equal(exceedsSyntaxHighlightByteCap('', 0), false);
  assert.equal(exceedsSyntaxHighlightByteCap('a', 0), true);
  assert.equal(exceedsSyntaxHighlightByteCap('abcd', 4), false);
  assert.equal(exceedsSyntaxHighlightByteCap('abcde', 4), true);

  // Korean Hangul: 3 UTF-8 bytes per UTF-16 code unit ('한한' = 2 chars, 6 UTF-8 bytes).
  assert.equal(exceedsSyntaxHighlightByteCap('한한', 6), false);
  assert.equal(exceedsSyntaxHighlightByteCap('한한', 5), true);

  // Emoji surrogate pair: 2 UTF-16 code units, 4 UTF-8 bytes.
  assert.equal(exceedsSyntaxHighlightByteCap('🚀', 4), false);
  assert.equal(exceedsSyntaxHighlightByteCap('🚀', 3), true);

  // Non-finite or negative caps fail closed (never silently disable the byte cap).
  assert.equal(exceedsSyntaxHighlightByteCap('a', Number.NaN), true);
  assert.equal(exceedsSyntaxHighlightByteCap('a', Number.POSITIVE_INFINITY), true);
  assert.equal(exceedsSyntaxHighlightByteCap('a', -1), true);
  assert.equal(exceedsSyntaxHighlightByteCap('', Number.NaN), false);
});

test('setMaxBytesToIgnoreSyntax rejects non-finite or negative values by falling back to default cap', () => {
  const previousCap = sharedDiffHighlighter.maxBytesToIgnoreSyntax;
  try {
    sharedDiffHighlighter.setMaxBytesToIgnoreSyntax(Number.NaN);
    assert.equal(sharedDiffHighlighter.maxBytesToIgnoreSyntax, DEFAULT_MAX_BYTES_TO_IGNORE_SYNTAX);
    sharedDiffHighlighter.setMaxBytesToIgnoreSyntax(Number.POSITIVE_INFINITY);
    assert.equal(sharedDiffHighlighter.maxBytesToIgnoreSyntax, DEFAULT_MAX_BYTES_TO_IGNORE_SYNTAX);
    sharedDiffHighlighter.setMaxBytesToIgnoreSyntax(-100);
    assert.equal(sharedDiffHighlighter.maxBytesToIgnoreSyntax, DEFAULT_MAX_BYTES_TO_IGNORE_SYNTAX);
  } finally {
    sharedDiffHighlighter.setMaxBytesToIgnoreSyntax(previousCap);
  }
});

test('sharedDiffHighlighter skips syntax highlighting for single-line minified diffs above the byte cap', () => {
  const previousCap = sharedDiffHighlighter.maxBytesToIgnoreSyntax;
  assert.equal(previousCap, DEFAULT_MAX_BYTES_TO_IGNORE_SYNTAX);
  try {
    // A single-line minified JS bundle (1 line << maxLineToIgnoreSyntax, but > 512 KiB).
    const minified = `const x="${'a'.repeat(DEFAULT_MAX_BYTES_TO_IGNORE_SYNTAX)}";`;
    assert.equal(minified.includes('\n'), false);
    assert.equal(sharedDiffHighlighter.getAST(minified, 'bundle.min.js', 'js'), undefined);

    // Ordinary JS under the byte cap highlights normally.
    const normal = sharedDiffHighlighter.getAST('const answer = 42;', 'sample.js', 'js');
    assert.ok(normal && Array.isArray(normal.children) && normal.children.length > 0);

    // Boundary check with custom cap and multi-byte UTF-8 single-line content.
    sharedDiffHighlighter.setMaxBytesToIgnoreSyntax(32);
    const versioned = createVersionedDiffHighlighter(3);
    assert.equal(versioned.maxBytesToIgnoreSyntax, 32);

    const exact = 'const s = "1234567890123456789";'; // 32 ASCII bytes
    assert.equal(Buffer.byteLength(exact, 'utf8'), 32);
    assert.ok(versioned.getAST(exact, 'exact.js', 'js'));

    const overUtf8 = 'const s = "한글테스트문장";'; // length < 32, UTF-8 bytes > 32
    assert.ok(overUtf8.length < 32);
    assert.ok(Buffer.byteLength(overUtf8, 'utf8') > 32);
    assert.equal(versioned.getAST(overUtf8, 'utf8.js', 'js'), undefined);
  } finally {
    sharedDiffHighlighter.setMaxBytesToIgnoreSyntax(previousCap);
  }
});
