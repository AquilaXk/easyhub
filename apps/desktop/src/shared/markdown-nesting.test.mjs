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
