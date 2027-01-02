import assert from 'node:assert/strict';
import test from 'node:test';

import {
  containsMarkdownMath,
  containsSingleDollarMath,
  findSingleDollarMathSpans,
  isLikelySingleDollarMath,
} from './markdown-math-detect.ts';
import { clearKatexRenderCache, createCachedRehypeKatex, getKatexRenderCacheStats } from './markdown-math-plugins.ts';
import { loadMarkdownMathSupport, parseMarkdownToHast, parseMarkdownToHastAsync } from './markdown-ast.ts';

function collectClasses(node, out = new Set()) {
  if (!node || typeof node !== 'object') return out;
  const classes = node.properties?.className;
  if (Array.isArray(classes)) for (const name of classes) out.add(String(name));
  if (Array.isArray(node.children)) for (const child of node.children) collectClasses(child, out);
  return out;
}

function hasKatex(node) {
  return collectClasses(node).has('katex');
}

function countKatex(node) {
  if (!node || typeof node !== 'object') return 0;
  const classes = node.properties?.className;
  let total = Array.isArray(classes) && classes.includes('katex') ? 1 : 0;
  if (Array.isArray(node.children)) {
    for (const child of node.children) total += countKatex(child);
  }
  return total;
}

test('single-dollar inline math heuristics accept real math and strictly exclude currency, shell vars, and code', () => {
  const validMath = [
    '$x$',
    'Let $n$ be positive.',
    'Formula $x^2 + y^2 = z^2$ holds.',
    'Inline $\\frac{a}{b} + \\alpha$ works.',
    'Complexity is $O(n \\log n)$.',
    'Function $f(x) = 2x + 1$ and $a_i$.',
    'Korean suffix $x^2$를 계산하면 $y_1$이 나온다.',
    'Price $5 and $y_2$ together.',
  ];
  for (const sample of validMath) {
    assert.equal(containsSingleDollarMath(sample), true, `should detect inline math: ${sample}`);
    assert.equal(containsMarkdownMath(sample), true, `containsMarkdownMath should be true: ${sample}`);
  }

  const excludedCases = [
    'Cost is $5 today.',
    'Total: $10.50 including tax.',
    'Budget is $1,000 for this quarter.',
    'Between $5 and $10 per seat.',
    'Range $5-$10 or $10–$20.',
    'US$50 and CA$20 are accepted.',
    'Price is $100/mo or $10k/yr.',
    'Check $HOME and $PATH in your shell.',
    `Expand ${'${VAR}'} and $1 in bash.`,
    'Path $HOME/$USER/bin is set.',
    'Env $FOO_BAR stays literal.',
    'Inline code `$x + y$` is not math.',
    '```sh\necho $x + y$\n```',
    '~~~\n$a^2 + b^2$\n~~~',
    'Escaped \\$x + y\\$ stays literal.',
  ];
  for (const sample of excludedCases) {
    assert.equal(containsSingleDollarMath(sample), false, `must exclude non-math: ${sample}`);
    assert.equal(containsMarkdownMath(sample), false, `containsMarkdownMath must be false: ${sample}`);
  }

  // Pure numbers and shell env names never pass the expression check directly.
  assert.equal(isLikelySingleDollarMath('5'), false);
  assert.equal(isLikelySingleDollarMath('10.50'), false);
  assert.equal(isLikelySingleDollarMath('1,000'), false);
  assert.equal(isLikelySingleDollarMath('HOME'), false);
  assert.equal(isLikelySingleDollarMath('PATH'), false);
  assert.equal(isLikelySingleDollarMath('{VAR}'), false);
  assert.equal(isLikelySingleDollarMath('1'), false);

  // Mixed line extracts ONLY the real inline math span, leaving $5 untouched.
  const mixed = findSingleDollarMathSpans('Price $5 and $y_2$ done');
  assert.deepEqual(
    mixed.map((span) => span.value),
    ['y_2']
  );
});

test('markdown pipeline renders single-dollar inline math with KaTeX while keeping currency/shell/code plain', async () => {
  await loadMarkdownMathSupport();
  const inlineAst = await parseMarkdownToHastAsync('Euler: $e^{i\\pi} + 1 = 0$ and $x^2$를 구하라.');
  assert.equal(countKatex(inlineAst), 2);

  const mixedAst = await parseMarkdownToHastAsync('Paid $5 and $10.50 while $x + y = z$ and `$a + b$` stayed code.');
  assert.equal(countKatex(mixedAst), 1);

  const currencyAst = await parseMarkdownToHastAsync(
    `Prices: $5, $10.50, $1,000, $5 and $10, $HOME, $PATH, ${'${VAR}'}, $1.`
  );
  assert.equal(hasKatex(currencyAst), false);

  const escapedAst = parseMarkdownToHast('Literal \\$x + y\\$ is not math.');
  assert.equal(hasKatex(escapedAst), false);
});

test('rehype-katex bounded LRU cache reuses rendered HAST, separates displayMode/options, and evicts LRU entries', async () => {
  await loadMarkdownMathSupport();
  clearKatexRenderCache();

  // Shared pipeline cache hits on repeated math across different paragraphs.
  parseMarkdownToHast('First: $a^2 + b^2 = c^2$');
  const afterFirst = getKatexRenderCacheStats();
  assert.equal(afterFirst.misses, 1);
  assert.equal(afterFirst.hits, 0);
  assert.equal(afterFirst.size, 1);

  parseMarkdownToHast('Second paragraph reuses $a^2 + b^2 = c^2$ cleanly');
  const afterSecond = getKatexRenderCacheStats();
  assert.equal(afterSecond.misses, 1);
  assert.equal(afterSecond.hits, 1);
  assert.equal(afterSecond.size, 1);

  // Display mode vs inline mode of the same expression cache separately.
  parseMarkdownToHast('$$\na^2 + b^2 = c^2\n$$');
  const afterDisplay = getKatexRenderCacheStats();
  assert.equal(afterDisplay.misses, 2);
  assert.equal(afterDisplay.size, 2);

  // Bounded capacity + LRU eviction + options separation + clone isolation.
  const cachedPlugin = createCachedRehypeKatex({ maxEntries: 3 });
  const runInline = (expr, options = {}) => {
    const tree = {
      type: 'root',
      children: [
        {
          type: 'element',
          tagName: 'code',
          properties: { className: ['language-math', 'math-inline'] },
          children: [{ type: 'text', value: expr }],
        },
      ],
    };
    cachedPlugin(options)(tree);
    return tree.children[0];
  };

  const firstNode = runInline('x_1');
  runInline('x_2');
  runInline('x_3');
  assert.equal(cachedPlugin.getStats().size, 3);

  // Mutating the returned node must NOT corrupt cached entries.
  firstNode.properties = { corrupted: true };
  const hitNode = runInline('x_1'); // Refreshes x_1 as most-recently-used; x_2 becomes LRU.
  assert.equal(hitNode.properties?.corrupted, undefined);
  assert.equal(cachedPlugin.getStats().hits, 1);

  // Adding x_4 evicts x_2 (LRU), keeping x_1 and x_3 cached.
  runInline('x_4');
  assert.equal(cachedPlugin.getStats().size, 3);
  const beforeChecks = cachedPlugin.getStats();
  runInline('x_1'); // hit
  runInline('x_3'); // hit
  assert.equal(cachedPlugin.getStats().hits, beforeChecks.hits + 2);
  assert.equal(cachedPlugin.getStats().misses, beforeChecks.misses);

  // Different macros option misses and caches separately.
  runInline('x_1', { macros: { '\\RR': '\\mathbb{R}' } });
  assert.equal(cachedPlugin.getStats().misses, beforeChecks.misses + 1);
  assert.equal(cachedPlugin.getStats().size, 3);
});
