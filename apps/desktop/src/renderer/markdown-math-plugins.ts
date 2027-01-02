import upstreamRehypeKatex, { type Options as RehypeKatexOptions } from 'rehype-katex';
import upstreamRemarkMath, { type Options as RemarkMathOptions } from 'remark-math';
import { registerIdleReclaim } from './idle-reclaim';
import { ensureKatexTextMetrics } from './katex-text-metrics';
import { parseSingleDollarInlineMath } from './markdown-plugins';

interface MathSyntaxNode {
  type?: string;
  tagName?: string;
  value?: unknown;
  properties?: Record<string, unknown>;
  children?: MathSyntaxNode[];
  position?: { start: { offset?: number }; end?: { offset?: number } };
}

const MATH_CLASS = /^(?:language-math|math-inline|math-display)$/;
const DISPLAY_MATH_CLASS = /\bmath-display\b/;

/** Default upper bound for cached rendered KaTeX HAST nodes. */
export const KATEX_RENDER_CACHE_MAX_ENTRIES = 384;

function classList(node: MathSyntaxNode | undefined): string[] {
  const raw = node?.properties?.className;
  if (Array.isArray(raw)) return raw.map(String);
  if (typeof raw === 'string') return raw.split(/\s+/).filter(Boolean);
  return [];
}

function isMathNode(node: MathSyntaxNode | undefined): boolean {
  return classList(node).some((name) => MATH_CLASS.test(name));
}

function isDisplayMathCode(node: MathSyntaxNode | undefined): boolean {
  const classes = classList(node);
  return classes.some((name) => DISPLAY_MATH_CLASS.test(name) || name === 'language-math');
}

function mathSource(node: MathSyntaxNode): string {
  if (node.type === 'text') return String(node.value ?? '');
  return Array.isArray(node.children) ? node.children.map(mathSource).join('') : '';
}

function cloneHastNode<T>(value: T): T {
  if (Array.isArray(value)) return value.map(cloneHastNode) as unknown as T;
  if (value && typeof value === 'object') {
    const out: Record<string, unknown> = {};
    for (const [key, entry] of Object.entries(value as Record<string, unknown>)) {
      if (key === 'position') continue;
      out[key] = cloneHastNode(entry);
    }
    return out as T;
  }
  return value;
}

function stableSerialize(value: unknown): string {
  if (value === null || value === undefined) return String(value);
  if (typeof value === 'string' || typeof value === 'number' || typeof value === 'boolean') {
    return JSON.stringify(value);
  }
  if (Array.isArray(value)) return `[${value.map(stableSerialize).join(',')}]`;
  if (typeof value === 'object') {
    const entries = Object.entries(value as Record<string, unknown>)
      .filter(([, entry]) => entry !== undefined && typeof entry !== 'function')
      .sort(([left], [right]) => left.localeCompare(right));
    return `{${entries.map(([key, entry]) => `${JSON.stringify(key)}:${stableSerialize(entry)}`).join(',')}}`;
  }
  return '';
}

export interface KatexRenderCacheStats {
  size: number;
  maxEntries: number;
  hits: number;
  misses: number;
}

class BoundedKatexLruCache {
  private readonly map = new Map<string, MathSyntaxNode>();
  private hits = 0;
  private misses = 0;

  constructor(readonly maxEntries: number) {}

  get(key: string): MathSyntaxNode | undefined {
    const existing = this.map.get(key);
    if (!existing) {
      this.misses += 1;
      return undefined;
    }
    this.hits += 1;
    // Refresh recency in insertion-ordered Map.
    this.map.delete(key);
    this.map.set(key, existing);
    return cloneHastNode(existing);
  }

  set(key: string, node: MathSyntaxNode): void {
    if (this.maxEntries <= 0) return;
    if (this.map.has(key)) {
      this.map.delete(key);
    } else if (this.map.size >= this.maxEntries) {
      const oldest = this.map.keys().next().value;
      if (oldest !== undefined) this.map.delete(oldest);
    }
    this.map.set(key, cloneHastNode(node));
  }

  clear(): void {
    this.map.clear();
    this.hits = 0;
    this.misses = 0;
  }

  stats(): KatexRenderCacheStats {
    return {
      size: this.map.size,
      maxEntries: this.maxEntries,
      hits: this.hits,
      misses: this.misses,
    };
  }
}

const sharedKatexCache = new BoundedKatexLruCache(KATEX_RENDER_CACHE_MAX_ENTRIES);

registerIdleReclaim(() => {
  sharedKatexCache.clear();
});

export function clearKatexRenderCache(): void {
  sharedKatexCache.clear();
}

export function getKatexRenderCacheStats(): KatexRenderCacheStats {
  return sharedKatexCache.stats();
}

/** Finds a display `<pre><code class="language-math ...">` wrapper when present. */
function displayMathChild(preNode: MathSyntaxNode): MathSyntaxNode | null {
  if (preNode.type !== 'element' || preNode.tagName !== 'pre') return null;
  const elements = (preNode.children ?? []).filter((child) => child.type === 'element');
  if (elements.length !== 1) return null;
  const code = elements[0];
  if (code?.tagName !== 'code' || !isDisplayMathCode(code)) return null;
  return code;
}

const NOOP_VFILE = { message() {} };

/** Creates a `rehype-katex` plugin backed by a deterministic bounded LRU cache
 *  keyed by math expression, displayMode, and KaTeX options/macros. */
export function createCachedRehypeKatex(config?: { maxEntries?: number }) {
  const cache =
    config?.maxEntries !== undefined ? new BoundedKatexLruCache(Math.max(1, config.maxEntries)) : sharedKatexCache;

  function cachedRehypeKatex(this: unknown, options?: RehypeKatexOptions) {
    const optionsKey = stableSerialize(options ?? {});
    const renderNode = (
      upstreamRehypeKatex as unknown as (opts?: RehypeKatexOptions) => (tree: MathSyntaxNode, file?: unknown) => void
    )(options);

    return (tree: MathSyntaxNode, file?: unknown) => {
      const vfile = file ?? NOOP_VFILE;
      const visit = (parent: MathSyntaxNode) => {
        const children = parent.children;
        if (!Array.isArray(children)) return;

        for (let index = 0; index < children.length; index += 1) {
          const child = children[index];
          if (child?.type !== 'element') continue;

          const displayCode = displayMathChild(child);
          const isInlineMath = !displayCode && child.tagName === 'code' && isMathNode(child);
          if (!displayCode && !isInlineMath) {
            visit(child);
            continue;
          }

          const displayMode = Boolean(displayCode);
          const expr = mathSource(displayCode ?? child);
          const cacheKey = `${displayMode ? 'D' : 'I'}\u0000${optionsKey}\u0000${expr}`;
          const cached = cache.get(cacheKey);
          if (cached) {
            if (child.position) cached.position = child.position;
            children[index] = cached;
            continue;
          }

          const syntheticRoot: MathSyntaxNode = {
            type: 'root',
            children: [cloneHastNode(child)],
          };
          renderNode(syntheticRoot, vfile);
          const rendered = syntheticRoot.children?.[0];
          if (rendered) {
            cache.set(cacheKey, rendered);
            if (child.position) rendered.position = child.position;
            children[index] = rendered;
          }
        }
      };
      visit(tree);
    };
  }

  return Object.assign(cachedRehypeKatex, {
    getStats: () => cache.stats(),
    clear: () => cache.clear(),
  });
}

// KaTeX lends characters it has no metrics for (CJK, …) the metrics of 'M',
// which lets their ink cross a fraction bar. Hand it the measured metrics of
// the math sources' characters before rehype-katex lays them out.
export function measureKatexTextGlyphs() {
  return (tree: MathSyntaxNode) => {
    const visit = (parent: MathSyntaxNode) => {
      if (!Array.isArray(parent.children)) return;
      for (const child of parent.children) {
        if (isMathNode(child)) ensureKatexTextMetrics(mathSource(child));
        else visit(child);
      }
    };
    visit(tree);
  };
}

/** Drop-in `remark-math` wrapper: keeps upstream `$$...$$` and fenced `math`
 *  parsing while adding heuristic single-dollar inline `$...$` math support
 *  that strictly excludes currency, shell variables, and code spans. */
export function remarkMath(this: unknown, options?: RemarkMathOptions) {
  const upstream = (upstreamRemarkMath as unknown as (this: unknown, opts?: RemarkMathOptions) => unknown).call(this, {
    ...options,
    singleDollarTextMath: false,
  });
  const singleDollarTransform = parseSingleDollarInlineMath();
  return (tree: MathSyntaxNode, file?: { value?: unknown }) => {
    if (typeof upstream === 'function') {
      (upstream as (tree: MathSyntaxNode, file?: unknown) => void)(tree, file);
    }
    singleDollarTransform(tree, file);
  };
}

export const rehypeKatex = createCachedRehypeKatex();
