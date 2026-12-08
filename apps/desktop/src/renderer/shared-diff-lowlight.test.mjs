import assert from 'node:assert/strict';
import test from 'node:test';

import {
  createVersionedDiffHighlighter,
  DEFAULT_MAX_BYTES_TO_IGNORE_SYNTAX,
  exceedsSyntaxHighlightByteCap,
  processAST,
  sharedDiffHighlighter,
} from './shared-diff-lowlight.ts';
import { ensureSharedLowlightLanguage } from './shared-lowlight-extra.ts';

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

test('processAST indexes multi-line highlighted tokens and bounds deep AST nesting', () => {
  const ast = sharedDiffHighlighter.getAST('const a = 1;\n// line two\nreturn a;\n', 'demo.js', 'js');
  const { syntaxFileObject, syntaxFileLineNumber } = processAST(ast);
  assert.equal(syntaxFileLineNumber, 4);
  assert.equal(syntaxFileObject[1].value, 'const a = 1;\n');
  assert.equal(syntaxFileObject[2].value, '// line two\n');
  assert.equal(syntaxFileObject[3].value, 'return a;\n');
  assert.equal(syntaxFileObject[4].value, '');
  assert.equal(syntaxFileObject[1].nodeList[0].node.startIndex, 0);
  assert.ok(syntaxFileObject[1].nodeList.some((entry) => entry.wrapper?.properties?.className?.includes('hljs-keyword')));

  // Deeply nested untrusted AST must terminate without overflowing the call stack.
  let deep = { type: 'text', value: 'leaf' };
  for (let i = 0; i < 600; i += 1) {
    deep = { type: 'element', properties: { className: ['hljs-meta'] }, children: [deep] };
  }
  const bounded = processAST({ children: [deep] });
  assert.equal(bounded.syntaxFileLineNumber, 1);
  assert.deepEqual(bounded.syntaxFileObject, {});
});

test('clean-room Vue SFC grammar highlights template, script (js/ts), and style (css/scss/stylus)', async () => {
  await ensureSharedLowlightLanguage('vue', 'App.vue');
  const sample = [
    '<template><div class="app">{{ count }}</div></template>',
    '<script setup lang="ts">',
    'const count: number = 1;',
    '</script>',
    '<style scoped lang="scss">',
    '$accent: #3b82f6;',
    '.app { color: $accent; }',
    '</style>',
  ].join('\n');
  const ast = sharedDiffHighlighter.getAST(sample, 'App.vue', 'vue');
  assert.ok(ast && Array.isArray(ast.children) && ast.children.length > 0);
  const { syntaxFileObject, syntaxFileLineNumber } = processAST(ast);
  assert.equal(syntaxFileLineNumber, 8);
  assert.ok(
    syntaxFileObject[3].nodeList.some((entry) => entry.wrapper?.properties?.className?.includes('hljs-keyword')),
    'TypeScript script block should produce hljs-keyword tokens'
  );
  assert.ok(
    syntaxFileObject[6].nodeList.some((entry) => entry.wrapper?.properties?.className?.includes('hljs-variable')),
    'SCSS style block should produce hljs-variable tokens'
  );

  // Custom elements, self-closing tags, attribute values, and quoted `>` in Vue generics must not misfire.
  const edgeSample = [
    '<template>',
    '  <script-runner>keep-xml</script-runner>',
    '  <style-box data-hint="<script>">keep-xml</style-box>',
    '</template>',
    '<script src="./external.js" />',
    '<script setup lang="ts" generic="T extends Record<string, number>">',
    'const value: number = 42;',
    '</script>',
  ].join('\n');
  const edgeAst = sharedDiffHighlighter.getAST(edgeSample, 'Edge.vue', 'vue');
  const topClasses = (edgeAst?.children ?? [])
    .filter((node) => node.type === 'element')
    .map((node) => node.properties?.className?.[0]);
  assert.deepEqual(topClasses, ['xml', 'typescript', 'xml']);

  // Uppercase tags/attributes match case-insensitively without leaking case-insensitivity into subLanguages,
  // and hyphenated custom attributes (`data-lang="ts"`) do not hijack `<script>` into TypeScript.
  const caseAndAttrSample = [
    '<SCRIPT LANG="TS">',
    'const n: number = 1;',
    '</SCRIPT>',
    '<script data-lang="ts">',
    'const plain = 2;',
    '</script>',
    '<STYLE SCOPED LANG="SCSS">',
    '$fg: #fff;',
    '</STYLE>',
  ].join('\n');
  const caseAst = sharedDiffHighlighter.getAST(caseAndAttrSample, 'Case.vue', 'vue');
  const caseClasses = (caseAst?.children ?? [])
    .filter((node) => node.type === 'element')
    .map((node) => node.properties?.className?.[0]);
  assert.deepEqual(caseClasses, ['xml', 'typescript', 'xml', 'javascript', 'xml', 'scss', 'xml']);
});
