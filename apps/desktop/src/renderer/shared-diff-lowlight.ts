import { getSharedLowlight } from './shared-lowlight';
import { resolveBasenameHighlightLanguage, resolveDiffHighlightLanguage } from './shared-lowlight-extra';

interface DiffSyntaxNode {
  type: string;
  value: string;
  startIndex: number;
  endIndex: number;
  lineNumber: number;
  properties?: { className?: string[]; [key: string]: unknown };
  children?: DiffSyntaxNode[];
}

interface DiffAstNode {
  type: string;
  value?: string;
  startIndex?: number;
  endIndex?: number;
  lineNumber?: number;
  properties?: { className?: string[]; [key: string]: unknown };
  children?: DiffAstNode[];
}

interface DiffSyntaxLine {
  value: string;
  lineNumber: number;
  valueLength: number;
  nodeList: Array<{ node: DiffSyntaxNode; wrapper?: DiffSyntaxNode }>;
}

// WHY: bounds explicit AST traversal depth against pathological syntax trees.
const MAX_AST_DEPTH = 256;

interface LineEntry {
  value: string;
  lineNumber: number;
  valueLength: number;
  nodeList: Array<{ node: DiffSyntaxNode; wrapper?: DiffSyntaxNode }>;
}

/**
 * Indexes a lowlight HAST tree into 1-based line records for `@git-diff-view/react`.
 * Traverses iteratively with a bounded depth stack and splits multi-line text leaves
 * across line boundaries without mutating input wrapper nodes unnecessarily.
 */
export function processAST(ast: { children?: DiffAstNode[] }): {
  syntaxFileObject: Record<number, DiffSyntaxLine>;
  syntaxFileLineNumber: number;
} {
  const lines: Record<number, LineEntry> = {};
  let currentLine = 1;

  const pushToken = (line: number, text: string, wrapper?: DiffSyntaxNode) => {
    const entry = lines[line];
    const startIndex = entry ? entry.valueLength : 0;
    const endIndex = startIndex + text.length - 1;
    const token: DiffSyntaxNode = {
      type: 'text',
      value: text,
      startIndex,
      endIndex,
      lineNumber: line,
    };
    if (!entry) {
      lines[line] = {
        value: text,
        lineNumber: line,
        valueLength: text.length,
        nodeList: [{ node: token, wrapper }],
      };
      return;
    }
    entry.value += text;
    entry.valueLength += text.length;
    entry.nodeList.push({ node: token, wrapper });
  };

  if (Array.isArray(ast?.children) && ast.children.length > 0) {
    const stack: Array<{ nodes: DiffAstNode[]; index: number; wrapper?: DiffSyntaxNode; depth: number }> = [
      { nodes: ast.children, index: 0, wrapper: undefined, depth: 0 },
    ];
    while (stack.length > 0) {
      const frame = stack[stack.length - 1]!;
      if (frame.index >= frame.nodes.length) {
        stack.pop();
        continue;
      }
      const node = frame.nodes[frame.index]!;
      frame.index += 1;

      if (node.type === 'text') {
        const raw = node.value ?? '';
        let cursor = 0;
        let nl = raw.indexOf('\n', cursor);
        while (nl !== -1) {
          pushToken(currentLine, raw.slice(cursor, nl + 1), frame.wrapper);
          currentLine += 1;
          cursor = nl + 1;
          nl = raw.indexOf('\n', cursor);
        }
        if (cursor < raw.length || raw.length === 0) {
          pushToken(currentLine, raw.slice(cursor), frame.wrapper);
        } else if (cursor === raw.length && raw.endsWith('\n')) {
          pushToken(currentLine, '', frame.wrapper);
        }
        continue;
      }

      if (Array.isArray(node.children) && node.children.length > 0 && frame.depth < MAX_AST_DEPTH) {
        stack.push({
          nodes: node.children,
          index: 0,
          wrapper: node as DiffSyntaxNode,
          depth: frame.depth + 1,
        });
      }
    }
  }

  return { syntaxFileObject: lines, syntaxFileLineNumber: currentLine };
}

export function _getAST(): Record<string, never> {
  return {};
}

// WHY: prevents single-line minified or giant diffs (which bypass line-count caps) from stalling syntax highlighting.
export const DEFAULT_MAX_BYTES_TO_IGNORE_SYNTAX = 512 * 1024;

let maxLineToIgnoreSyntax = 2000;
let maxBytesToIgnoreSyntax = DEFAULT_MAX_BYTES_TO_IGNORE_SYNTAX;
const ignoreSyntaxHighlightList: Array<string | RegExp> = [];

/** Computes UTF-8 byte length in a single zero-allocation pass, stopping early once `limit` is exceeded. */
function exceedsUtf8ByteLength(text: string, limit: number): boolean {
  let bytes = 0;
  for (let i = 0; i < text.length; i += 1) {
    const code = text.charCodeAt(i);
    if (code <= 0x7f) {
      bytes += 1;
    } else if (code <= 0x7ff) {
      bytes += 2;
    } else if (code >= 0xd800 && code <= 0xdbff && i + 1 < text.length) {
      const next = text.charCodeAt(i + 1);
      if (next >= 0xdc00 && next <= 0xdfff) {
        bytes += 4;
        i += 1;
      } else {
        bytes += 3;
      }
    } else {
      bytes += 3;
    }
    if (bytes > limit) return true;
  }
  return false;
}

/** Returns true when `raw` exceeds `maxBytes` UTF-8 bytes without allocating buffers for large strings. Fails closed on non-finite caps. */
export function exceedsSyntaxHighlightByteCap(raw: string, maxBytes: number): boolean {
  if (!Number.isFinite(maxBytes) || maxBytes <= 0) return raw.length > 0;
  if (raw.length > maxBytes) return true;
  if (raw.length * 3 <= maxBytes) return false;
  return exceedsUtf8ByteLength(raw, maxBytes);
}

export const sharedDiffHighlighter = {
  name: 'lowlight',
  type: 'class' as const,
  get maxLineToIgnoreSyntax() {
    return maxLineToIgnoreSyntax;
  },
  setMaxLineToIgnoreSyntax(value: number) {
    maxLineToIgnoreSyntax = value;
  },
  get maxBytesToIgnoreSyntax() {
    return maxBytesToIgnoreSyntax;
  },
  setMaxBytesToIgnoreSyntax(value: number) {
    maxBytesToIgnoreSyntax = Number.isFinite(value) && value >= 0 ? value : DEFAULT_MAX_BYTES_TO_IGNORE_SYNTAX;
  },
  get ignoreSyntaxHighlightList() {
    return ignoreSyntaxHighlightList;
  },
  setIgnoreSyntaxHighlightList(list: Array<string | RegExp>) {
    ignoreSyntaxHighlightList.length = 0;
    ignoreSyntaxHighlightList.push(...list);
  },
  getAST(raw: string, fileName?: string, lang?: string): ReturnType<ReturnType<typeof getSharedLowlight>['highlight']> {
    if (typeof raw !== 'string' || exceedsSyntaxHighlightByteCap(raw, maxBytesToIgnoreSyntax)) {
      return undefined as unknown as ReturnType<ReturnType<typeof getSharedLowlight>['highlight']>;
    }
    if (
      fileName &&
      ignoreSyntaxHighlightList.some((item) => (item instanceof RegExp ? item.test(fileName) : fileName === item))
    ) {
      return undefined as unknown as ReturnType<ReturnType<typeof getSharedLowlight>['highlight']>;
    }
    const lowlight = getSharedLowlight();
    const basenameLang = resolveBasenameHighlightLanguage(fileName);
    if (basenameLang && lowlight.registered(basenameLang)) {
      return lowlight.highlight(basenameLang, raw);
    }
    if (lang && lowlight.registered(lang)) {
      return lowlight.highlight(lang, raw);
    }
    const resolved = resolveDiffHighlightLanguage(lang, fileName);
    if (resolved && lowlight.registered(resolved)) {
      return lowlight.highlight(resolved, raw);
    }
    return undefined as unknown as ReturnType<ReturnType<typeof getSharedLowlight>['highlight']>;
  },
  processAST,
  hasRegisteredCurrentLang(lang: string) {
    const lowlight = getSharedLowlight();
    if (lowlight.registered(lang)) return true;
    const resolved = resolveDiffHighlightLanguage(lang, lang);
    return resolved !== null && lowlight.registered(resolved);
  },
  getHighlighterEngine() {
    return getSharedLowlight();
  },
};

/** Returns a highlighter handle with a bumped name so `@git-diff-view` re-runs `initSyntax` after a lazy grammar loads. */
export function createVersionedDiffHighlighter(version: number): typeof sharedDiffHighlighter {
  if (version <= 0) return sharedDiffHighlighter;
  return {
    ...sharedDiffHighlighter,
    name: `lowlight-v${version}`,
    get maxLineToIgnoreSyntax() {
      return sharedDiffHighlighter.maxLineToIgnoreSyntax;
    },
    get maxBytesToIgnoreSyntax() {
      return sharedDiffHighlighter.maxBytesToIgnoreSyntax;
    },
    get ignoreSyntaxHighlightList() {
      return sharedDiffHighlighter.ignoreSyntaxHighlightList;
    },
  };
}

export const highlighter = sharedDiffHighlighter;
export const versions = '0.1.8';
