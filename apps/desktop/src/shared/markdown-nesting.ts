/**
 * Markdown nesting depth caps to prevent stack overflow and quadratic-time DoS
 * in `marked` and `remark-parse` on pathological blockquote or list nesting.
 *
 * Adapted from DeerFlow (`frontend/src/core/streamdown/preprocess.ts` and
 * `fences.ts`, MIT License; see `NOTICE.md` and `LICENSES/MIT.txt`).
 * Copyright (c) 2025 Bytedance Ltd. and/or its affiliates
 * Copyright (c) 2025-2026 DeerFlow Authors
 */

// WHY: `marked` and `remark-parse` recurse once per blockquote level and overflow
// the call stack near ~2,000 levels; 100 levels far exceeds legitimate prose.
export const MAX_BLOCKQUOTE_DEPTH = 100;

// WHY: Each nested list level needs ~2 columns of indentation; capping leading
// whitespace at 200 columns bounds effective list nesting near 100 levels.
export const MAX_LIST_INDENT = 200;

const INDENTED_CODE_RE = /^(?: {4}|\t)/;
const FENCE_MARKER_RE = /^ {0,3}(`{3,}|~{3,})/;
const BLOCKQUOTE_PREFIX_RE = /^ {0,3}(?:[ \t]*>)+/;
const DEEP_BLOCKQUOTE_HINT_RE = new RegExp(`^(?:[ \\t]*>){${MAX_BLOCKQUOTE_DEPTH + 1}}`, 'm');
const DEEP_INDENT_HINT_RE = new RegExp(`^[ \\t]{${MAX_LIST_INDENT + 1},}`, 'm');

function isClosingFence(line: string, fence: string): boolean {
  const trimmedLine = line.trimEnd();
  const indentationLength = trimmedLine.length - trimmedLine.trimStart().length;
  const fenceMarker = trimmedLine.slice(indentationLength);
  const fenceChar = fence.charAt(0);
  if (indentationLength > 3 || !fenceMarker.startsWith(fenceChar)) {
    return false;
  }
  if (fenceMarker.length < fence.length) {
    return false;
  }
  for (let i = 0; i < fenceMarker.length; i++) {
    if (fenceMarker.charAt(i) !== fenceChar) {
      return false;
    }
  }
  return true;
}

function advanceFence(line: string, fenceMarker: string | null): { nextFence: string | null; isFenceLine: boolean } {
  const match = FENCE_MARKER_RE.exec(line);
  if (!match) {
    return { nextFence: fenceMarker, isFenceLine: false };
  }
  const marker = match[1]!;
  if (fenceMarker === null) {
    return { nextFence: marker, isFenceLine: true };
  }
  if (isClosingFence(line, fenceMarker)) {
    return { nextFence: null, isFenceLine: true };
  }
  return { nextFence: fenceMarker, isFenceLine: true };
}

export function capBlockquoteNesting(markdown: string): string {
  if (!DEEP_BLOCKQUOTE_HINT_RE.test(markdown)) {
    return markdown;
  }

  let fenceMarker: string | null = null;
  return markdown
    .split('\n')
    .map((line) => {
      const fence = advanceFence(line, fenceMarker);
      fenceMarker = fence.nextFence;
      if (fence.isFenceLine || fenceMarker !== null || INDENTED_CODE_RE.test(line)) {
        return line;
      }
      const match = BLOCKQUOTE_PREFIX_RE.exec(line);
      if (!match) {
        return line;
      }
      const prefix = match[0];
      let depth = 0;
      for (let i = 0; i < prefix.length; i++) {
        if (prefix.charAt(i) === '>') {
          depth += 1;
          if (depth > MAX_BLOCKQUOTE_DEPTH) {
            return line.slice(0, i) + line.slice(prefix.length);
          }
        }
      }
      return line;
    })
    .join('\n');
}

export function capListNesting(markdown: string): string {
  if (!DEEP_INDENT_HINT_RE.test(markdown)) {
    return markdown;
  }

  let fenceMarker: string | null = null;
  return markdown
    .split('\n')
    .map((line) => {
      const fence = advanceFence(line, fenceMarker);
      fenceMarker = fence.nextFence;
      if (fence.isFenceLine || fenceMarker !== null) {
        return line;
      }
      const whitespace = /^[ \t]*/.exec(line)![0];
      if (whitespace.length <= MAX_LIST_INDENT) {
        return line;
      }
      return ' '.repeat(MAX_LIST_INDENT) + line.slice(whitespace.length);
    })
    .join('\n');
}

export function capMarkdownNesting(markdown: string): string {
  return capListNesting(capBlockquoteNesting(markdown));
}

export function hasExcessiveMarkdownNesting(markdown: string): boolean {
  return capMarkdownNesting(markdown) !== markdown;
}
