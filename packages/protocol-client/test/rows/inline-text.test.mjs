import assert from 'node:assert/strict';
import test from 'node:test';

import { clipPlain, safeInlineText, stripAnsiEscapes } from '../../src/rows/tool-card-model/inline-text.mjs';

test('stripAnsiEscapes removes CSI, SGR, OSC hyperlinks (BEL/ST), DCS/APC, nF, 2-byte ESC, and 8-bit C1 sequences', () => {
  assert.equal(stripAnsiEscapes('plain text'), 'plain text');
  assert.equal(stripAnsiEscapes('\x1b[31mred\x1b[0m and \x1b[1;38;5;208morange\x1b[m'), 'red and orange');
  assert.equal(stripAnsiEscapes('\x1b]8;;https://example.com\x07click\x1b]8;;\x07'), 'click');
  assert.equal(stripAnsiEscapes('\x1b]8;;https://example.com\x1b\\link\x1b]8;;\x1b\\'), 'link');
  assert.equal(stripAnsiEscapes('\x1b]0;Window Title\x9cbody'), 'body');
  assert.equal(stripAnsiEscapes('\x1bP+q544e\x1b\\ok\x1b_app\x1b\\done'), 'okdone');
  assert.equal(stripAnsiEscapes('\x1b(Bhello\x1b7\x1b8\x1bcworld'), 'helloworld');
  assert.equal(stripAnsiEscapes('\x9b32mgreen\x9b0m \x9d0;title\x9ctext'), 'green text');
});

test('stripAnsiEscapes handles malformed, unterminated, empty, and huge inputs in linear time', () => {
  assert.equal(stripAnsiEscapes(''), '');
  assert.equal(stripAnsiEscapes(null), '');
  assert.equal(stripAnsiEscapes('ok\x1b]8;;unterminated-url'), 'ok');
  assert.equal(stripAnsiEscapes('\x1b]0;broken\x1b[31mred\x1b[0m'), 'red');
  assert.equal(stripAnsiEscapes('prefix \x1b]0;broken\x18recovered'), 'prefix recovered');
  assert.equal(stripAnsiEscapes('hello \u009d world'), 'hello \u009d world');
  assert.equal(stripAnsiEscapes('\u009d stray \x1b[31mred\x1b[0m \u009d0;title\x9ctail'), '\u009d stray red tail');
  assert.equal(stripAnsiEscapes('lone\x1b'), 'lone\x1b');
  // Pathological repeating ESC [, unterminated params, and stray C1 bytes must stay linear-time.
  const huge = `${'\x1b['.repeat(50_000)}\ntail`;
  const started = performance.now();
  const stripped = stripAnsiEscapes(huge);
  assert.ok(performance.now() - started < 500, 'stripAnsiEscapes must stay linear-time');
  assert.ok(stripped.endsWith('\ntail'));
  const hugeParams = `\x1b[${'0;'.repeat(50_000)}\ntail`;
  assert.ok(stripAnsiEscapes(hugeParams).endsWith('\ntail'));
  const hugeC1Start = performance.now();
  const hugeC1 = `${'\u009d'.repeat(50_000)}\x1b[32mok\x1b[0m`;
  assert.ok(stripAnsiEscapes(hugeC1).endsWith('ok'));
  assert.ok(performance.now() - hugeC1Start < 500, 'stray 8-bit C1 scan must stay linear-time');
});

test('safeInlineText and clipPlain sanitize ANSI escapes and C0 controls into single-line summaries', () => {
  assert.equal(safeInlineText('\x1b[36mfoo\x1b[0m\r\n\tbar\x00baz'), 'foo bar baz');
  assert.equal(clipPlain('\x1b[1mabcdef\x1b[0m', 4), 'abc…');
});
