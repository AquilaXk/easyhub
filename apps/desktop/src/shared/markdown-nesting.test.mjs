import assert from 'node:assert/strict';
import test from 'node:test';

import {
  capBlockquoteNesting,
  capListNesting,
  capMarkdownNesting,
  hasExcessiveMarkdownNesting,
  MAX_BLOCKQUOTE_DEPTH,
  MAX_LIST_INDENT,
} from './markdown-nesting.ts';
import { parseMarkdownToHast } from '../renderer/markdown-ast.ts';
import { richMarkdownBodySupport } from '../renderer/rich-markdown/rich-markdown-support.ts';
import { markdownBlockSpans, semanticMarkdown } from '../renderer/rich-markdown/rich-markdown-codec.ts';
import { inlineExportDocument } from '../main/visualize/export-offscreen.ts';

test('normal markdown passes through unchanged by reference', () => {
  const normal = '> quote\n>> deeper\n- item\n  - nested\n    - leaf\n';
  assert.equal(capMarkdownNesting(normal), normal);
  assert.equal(hasExcessiveMarkdownNesting(normal), false);
});

test('blockquote nesting beyond MAX_BLOCKQUOTE_DEPTH is capped while preserving text', () => {
  const deep = `${'>'.repeat(2500)} hello`;
  const capped = capBlockquoteNesting(deep);
  assert.equal(capped, `${'>'.repeat(MAX_BLOCKQUOTE_DEPTH)} hello`);
  assert.equal(hasExcessiveMarkdownNesting(deep), true);

  const exact = `${'>'.repeat(MAX_BLOCKQUOTE_DEPTH)} exact`;
  assert.equal(capBlockquoteNesting(exact), exact);
});

test('list indentation beyond MAX_LIST_INDENT is capped while preserving content', () => {
  const deep = `${' '.repeat(400)}- item`;
  const capped = capListNesting(deep);
  assert.equal(capped, `${' '.repeat(MAX_LIST_INDENT)}- item`);
  assert.equal(hasExcessiveMarkdownNesting(deep), true);

  const exact = `${' '.repeat(MAX_LIST_INDENT)}- exact`;
  assert.equal(capListNesting(exact), exact);
});

test('fenced and indented code blocks are never altered', () => {
  const deepQuotes = `${'>'.repeat(300)} inside`;
  const deepIndent = `${' '.repeat(300)}- inside`;

  const backtickFence = `\`\`\`md\n${deepQuotes}\n${deepIndent}\n\`\`\``;
  assert.equal(capMarkdownNesting(backtickFence), backtickFence);

  // Shorter backtick fence inside a tilde fence must not prematurely close the fence.
  const nestedFence = `~~~~\n\`\`\`md\n${deepQuotes}\n\`\`\`\n${deepIndent}\n~~~~`;
  assert.equal(capMarkdownNesting(nestedFence), nestedFence);

  // 4-space indented code preserves `>` runs verbatim.
  const indentedCode = `    ${deepQuotes}`;
  assert.equal(capBlockquoteNesting(indentedCode), indentedCode);

  // Top-level fence is not prematurely closed by a tab-indented fence (4 columns > 3).
  const tabInsideFence = `\`\`\`\n\t\`\`\`\n${deepQuotes}\n\`\`\``;
  assert.equal(capMarkdownNesting(tabInsideFence), tabInsideFence);

  // Top-level indented code after a terminated list stays verbatim.
  const codeAfterList = `- item\n\nparagraph\n\n    ${deepQuotes}`;
  assert.equal(capBlockquoteNesting(codeAfterList), codeAfterList);

  // Legitimate fenced code block immediately after a single-line link reference definition stays verbatim.
  const fenceAfterLinkRef = `[a]: https://example.com\n\`\`\`md\n${deepQuotes}\n\`\`\``;
  assert.equal(capMarkdownNesting(fenceAfterLinkRef), fenceAfterLinkRef);
});

test('pathological blockquote and list payloads do not overflow remark-parse or marked', () => {
  const bombQuote = `${'> '.repeat(3000)}boom`;
  const bombList = Array.from({ length: 1200 }, (_, i) => `${'  '.repeat(i)}- x`).join('\n');

  const quoteAst = parseMarkdownToHast(bombQuote);
  assert.equal(quoteAst.type, 'root');
  const listAst = parseMarkdownToHast(bombList);
  assert.equal(listAst.type, 'root');

  assert.equal(richMarkdownBodySupport(bombQuote).ok, false);
  assert.equal(richMarkdownBodySupport(bombList).ok, false);

  assert.equal(markdownBlockSpans(bombQuote), null);
  assert.equal(markdownBlockSpans(bombList), null);
  assert.ok(semanticMarkdown(bombQuote).includes('boom'));
  assert.ok(semanticMarkdown(bombList).includes('x'));
});

test('inline nested containers, mixed list+blockquote chains, and invalid backtick fences are capped', async () => {
  const vectors = [
    `\`\`\`x\`y\n${'> '.repeat(3000)}boom`,
    `- ${'> '.repeat(3000)}boom`,
    `1. ${'> '.repeat(3000)}boom`,
    `${'- '.repeat(2000)}boom`,
    `${'- > '.repeat(1500)}boom`,
    `> ${'- '.repeat(2000)}boom`,
    `${'\t'.repeat(100)}- boom`,
  ];
  for (const payload of vectors) {
    assert.equal(hasExcessiveMarkdownNesting(payload), true);
    assert.equal(parseMarkdownToHast(payload).type, 'root');
    assert.equal(richMarkdownBodySupport(payload).ok, false);
    assert.equal(markdownBlockSpans(payload), null);
    assert.ok(semanticMarkdown(payload).includes('boom'));
  }

  const exported = await inlineExportDocument({ kind: 'markdown', source: `${'> '.repeat(3000)}boom` });
  assert.ok(exported.files['index.html'].body.toString('utf8').includes('boom'));
});

test('CR line endings, list-indented containers, and list-scoped fences cannot bypass nesting caps', async () => {
  const deepQuote = `${'> '.repeat(3000)}boom`;
  const deepDash = `${'- '.repeat(2000)}boom`;
  const deepList = Array.from({ length: 1200 }, (_, i) => `${'  '.repeat(i)}- x`).join('\n');
  const crDeepList = Array.from({ length: 1200 }, (_, i) => `${'  '.repeat(i)}- x`).join('\r');

  const crQuote = `hello\r${deepQuote}`;
  const cappedCr = capBlockquoteNesting(crQuote);
  assert.ok(cappedCr.includes('\r') && !cappedCr.includes('\n'), 'CR line endings are preserved');
  assert.equal(hasExcessiveMarkdownNesting(crQuote), true);

  const vectors = [
    [crQuote, 'boom'],
    [`hello\r${crDeepList}`, 'x'],
    [`- a\n    ${deepQuote}`, 'boom'],
    [`- a\n\t${deepQuote}`, 'boom'],
    [`- a\n\n    ${deepQuote}`, 'boom'],
    [`- a\n  - b\n    ${deepDash}`, 'boom'],
    [`100. a\n     ${deepQuote}`, 'boom'],
    [`- a\n  \`\`\`\n${deepQuote}`, 'boom'],
    [`- a\n  ~~~\n${deepQuote}`, 'boom'],
    [`1. a\n   \`\`\`\n${deepQuote}`, 'boom'],
    [`- a\n  \`\`\`\n\t\`\`\`\n${deepQuote}`, 'boom'],
    [`- a\n  \`\`\`\n${deepList}`, 'x'],
  ];

  for (const [payload, needle] of vectors) {
    assert.equal(hasExcessiveMarkdownNesting(payload), true);
    assert.equal(parseMarkdownToHast(payload).type, 'root');
    assert.equal(richMarkdownBodySupport(payload).ok, false);
    assert.equal(markdownBlockSpans(payload), null);
    assert.ok(semanticMarkdown(payload).includes(needle));
  }

  for (const markedPayload of [crQuote, `- a\n    ${deepQuote}`, `- a\n  \`\`\`\n${deepQuote}`]) {
    const exported = await inlineExportDocument({ kind: 'markdown', source: markedPayload });
    assert.ok(exported.files['index.html'].body.toString('utf8').includes('boom'));
  }
});

test('pass-ordering, empty/non-interrupting list items, HTML blocks, and link-ref definitions cannot desync fences', async () => {
  const deepQuote = `${'> '.repeat(3000)}boom`;
  const nestedList100 = Array.from({ length: 100 }, (_, i) => `${'  '.repeat(i)}- x`).join('\n');

  const vectors = [
    `${nestedList100}\n${' '.repeat(204)}${deepQuote}`,
    `${nestedList100}\n${'\t'.repeat(51)}${deepQuote}`,
    `-\n\n    \`\`\`\n  ${deepQuote}`,
    `paragraph\n2. a\n    \`\`\`\n   ${deepQuote}`,
    `paragraph\n-\n    \`\`\`\n  ${deepQuote}`,
    `<pre>\n\`\`\`\n</pre>\n${deepQuote}`,
    `<!--\n\`\`\`\n-->\n${deepQuote}`,
    `<div>\n\`\`\`\n\n${deepQuote}`,
    `<custom-el>\n\`\`\`\n\n${deepQuote}`,
    `[a]: /url "line1\n\`\`\`\nline2"\n${deepQuote}`,
    `[a\n\`\`\`\nb]: /url\n${deepQuote}`,
    `[a]: /url\n"line1\n\`\`\`\nline2"\n${deepQuote}`,
    `- <pre>\n  \`\`\`\n  </pre>\n  ${deepQuote}`,
    `- [a]: /url "line1\n  \`\`\`\n  line2"\n  ${deepQuote}`,
  ];

  for (const payload of vectors) {
    assert.equal(hasExcessiveMarkdownNesting(payload), true);
    assert.equal(parseMarkdownToHast(payload).type, 'root');
    assert.equal(richMarkdownBodySupport(payload).ok, false);
    assert.equal(markdownBlockSpans(payload), null);
    assert.ok(semanticMarkdown(payload).includes('boom'));
  }

  for (const markedPayload of [
    `${nestedList100}\n${' '.repeat(204)}${deepQuote}`,
    `-\n\n    \`\`\`\n  ${deepQuote}`,
    `<pre>\n\`\`\`\n</pre>\n${deepQuote}`,
    `[a]: /url "line1\n\`\`\`\nline2"\n${deepQuote}`,
    `- <pre>\n  \`\`\`\n  </pre>\n  ${deepQuote}`,
  ]) {
    const exported = await inlineExportDocument({ kind: 'markdown', source: markedPayload });
    assert.ok(exported.files['index.html'].body.toString('utf8').includes('boom'));
  }
});

test('list-inline fences, bogus link-ref defs, blockquote lazy continuations, and blockquote nested lists cannot crash or hang', async () => {
  const deepQuote = `${'> '.repeat(3000)}boom`;
  const bqDeepList800 = Array.from({ length: 800 }, (_, i) => `> ${'  '.repeat(i)}- a`).join('\n');
  const bqDeepList1500 = Array.from({ length: 1500 }, (_, i) => `> ${'  '.repeat(i)}- a`).join('\n');
  const bqNestedDeepList = Array.from({ length: 800 }, (_, i) => `> > ${'\t'.repeat(i)}- a`).join('\n');

  const vectors = [
    [`- \`\`\`\n  \`\`\`\n  ${deepQuote}`, 'boom'],
    [`- \`\`\`\n  \`\`\`\n  ${deepQuote}\n  \`\`\``, 'boom'],
    [`-\t\`\`\`\n\t\`\`\`\n\t${deepQuote}`, 'boom'],
    [`-\t\`\`\`\n\t\`\`\`\n\t${deepQuote}\n\t\`\`\``, 'boom'],
    [`[a\n\`\`\`]\n\`\`\`\n${deepQuote}`, 'boom'],
    [`[a\n\`\`\`]\n\`\`\`\n${deepQuote}\n\`\`\``, 'boom'],
    [`[a\n\`\`\`\n\n\`\`\`\n${deepQuote}`, 'boom'],
    [`[a\n\`\`\`\n\n\`\`\`\n${deepQuote}\n\`\`\``, 'boom'],
    [`[a]:\n\`\`\`\n\`\`\`\n${deepQuote}`, 'boom'],
    [`[a]:\n\`\`\`\n\`\`\`\n${deepQuote}\n\`\`\``, 'boom'],
    [`[a]: /u "x\n\`\`\`\n"\n\`\`\`\n${deepQuote}`, 'boom'],
    [`[a]: /u "x\n\`\`\`\n"\n\`\`\`\n${deepQuote}\n\`\`\``, 'boom'],
    [`[a]: /u "x\n\`\`\`\n"\n\n\`\`\`\n${deepQuote}\n\`\`\``, 'boom'],
    [`[a]: /u\n    "title\n\`\`\`\n"\n${deepQuote}\n\`\`\``, 'boom'],
    [`> foo\n2. a\n    \`\`\`\n   ${deepQuote}`, 'boom'],
    [`> foo\n2. a\n    ${deepQuote}`, 'boom'],
    [`> foo\n    ${deepQuote}`, 'boom'],
    [`- item\nparagraph\n\n    ${deepQuote}`, 'boom'],
    [`<pre>\n</script>\n\`\`\`\n</pre>\n${deepQuote}\n\`\`\``, 'boom'],
    [`<style>\n</pre>\n\`\`\`\n</style>\n${deepQuote}\n\`\`\``, 'boom'],
    [`<pre></script>\n\`\`\`\n</pre>\n${deepQuote}\n\`\`\``, 'boom'],
    [`<textarea>\n</script>\n\`\`\`\n</textarea>\n${deepQuote}\n\`\`\``, 'boom'],
    [`p\n<style>\n</script>\n\`\`\`\n</style>\n${deepQuote}\n\`\`\``, 'boom'],
    [`<pre\t>\n</script>\n\`\`\`\n</pre>\n${deepQuote}\n\`\`\``, 'boom'],
    [`\`\`\`\nx\n\`\`\`\t\n\`\`\`\n${deepQuote}\n\`\`\``, 'boom'],
    [`- item\n[a]: /url\nfoo\n\n    ${deepQuote}`, 'boom'],
    [`- item\n[a]: /url "t"\nfoo\n\n    ${deepQuote}`, 'boom'],
    [`- item\n<!DOCTYPE html>\nfoo\n\n    ${deepQuote}`, 'boom'],
    [`- item\n<?x?>\nfoo\n\n    ${deepQuote}`, 'boom'],
    [`- item\n<![CDATA[x]]>\nfoo\n\n    ${deepQuote}`, 'boom'],
    [bqDeepList800, 'a'],
    [bqNestedDeepList, 'a'],
  ];

  for (const [payload, needle] of vectors) {
    assert.equal(hasExcessiveMarkdownNesting(payload), true);
    assert.equal(parseMarkdownToHast(payload).type, 'root');
    assert.equal(richMarkdownBodySupport(payload).ok, false);
    assert.equal(markdownBlockSpans(payload), null);
    assert.ok(semanticMarkdown(payload).includes(needle));
    const exported = await inlineExportDocument({ kind: 'markdown', source: payload });
    assert.ok(exported.files['index.html'].body.toString('utf8').includes(needle));
  }

  // 1500-line blockquote nested list must stay bounded without multi-second quadratic hang.
  const t0 = performance.now();
  assert.equal(hasExcessiveMarkdownNesting(bqDeepList1500), true);
  assert.equal(parseMarkdownToHast(bqDeepList1500).type, 'root');
  const exported1500 = await inlineExportDocument({ kind: 'markdown', source: bqDeepList1500 });
  assert.ok(exported1500.files['index.html'].body.toString('utf8').includes('a'));
  assert.ok(performance.now() - t0 < 5000, '1500-line blockquote nested list parsed without DoS hang');
});
