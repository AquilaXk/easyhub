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
    // CommonMark §4.5: a backtick fence's info string cannot contain backticks;
    // otherwise the line is ordinary inline code, not an opening fence.
    if (marker.charCodeAt(0) === 96 && line.indexOf('`', match[0].length) !== -1) {
      return { nextFence: null, isFenceLine: false };
    }
    return { nextFence: marker, isFenceLine: true };
  }
  if (isClosingFence(line, fenceMarker)) {
    return { nextFence: null, isFenceLine: true };
  }
  return { nextFence: fenceMarker, isFenceLine: true };
}

/**
 * Scans a line's leading CommonMark container prefix (any combination of
 * blockquote `>` and list markers `- `, `* `, `+ `, `1. `, `1) `) and drops
 * excess markers once nesting exceeds `MAX_BLOCKQUOTE_DEPTH`.
 */
function capLineContainerPrefix(line: string): string {
  const len = line.length;
  if (len <= MAX_BLOCKQUOTE_DEPTH) {
    return line;
  }
  let pos = 0;
  while (pos < len && pos < 3 && line.charCodeAt(pos) === 32) {
    pos += 1;
  }
  let depth = 0;
  let cutAt = -1;
  let lastValidEnd = pos;

  while (pos < len) {
    while (pos < len && (line.charCodeAt(pos) === 32 || line.charCodeAt(pos) === 9)) {
      pos += 1;
    }
    if (pos >= len) {
      break;
    }
    const code = line.charCodeAt(pos);
    let nextPos = -1;
    if (code === 62) {
      // `>` blockquote marker
      nextPos = pos + 1;
    } else if (code === 45 || code === 42 || code === 43) {
      // `-`, `*`, `+` bullet list marker (must be followed by space, tab, or EOL)
      if (pos + 1 === len || line.charCodeAt(pos + 1) === 32 || line.charCodeAt(pos + 1) === 9) {
        nextPos = pos + 1;
      }
    } else if (code >= 48 && code <= 57) {
      // Ordered list marker: 1..9 digits followed by `.` or `)` then space, tab, or EOL
      let d = pos;
      while (d < len && d - pos < 9 && line.charCodeAt(d) >= 48 && line.charCodeAt(d) <= 57) {
        d += 1;
      }
      if (d < len && (line.charCodeAt(d) === 46 || line.charCodeAt(d) === 41)) {
        if (d + 1 === len || line.charCodeAt(d + 1) === 32 || line.charCodeAt(d + 1) === 9) {
          nextPos = d + 1;
        }
      }
    }
    if (nextPos === -1) {
      break;
    }
    depth += 1;
    if (depth === MAX_BLOCKQUOTE_DEPTH + 1) {
      cutAt = pos;
    }
    pos = nextPos;
    lastValidEnd = pos;
  }

  if (cutAt === -1) {
    return line;
  }
  return line.slice(0, cutAt) + line.slice(lastValidEnd);
}

export function capBlockquoteNesting(markdown: string): string {
  if (markdown.length <= MAX_BLOCKQUOTE_DEPTH) {
    return markdown;
  }

  let fenceMarker: string | null = null;
  let changed = false;
  const lines = markdown.split('\n');
  for (let i = 0; i < lines.length; i++) {
    const line = lines[i]!;
    const fence = advanceFence(line, fenceMarker);
    fenceMarker = fence.nextFence;
    if (fence.isFenceLine || fenceMarker !== null || INDENTED_CODE_RE.test(line)) {
      continue;
    }
    const capped = capLineContainerPrefix(line);
    if (capped !== line) {
      lines[i] = capped;
      changed = true;
    }
  }
  return changed ? lines.join('\n') : markdown;
}

export function capListNesting(markdown: string): string {
  if (markdown.length <= MAX_LIST_INDENT / 4) {
    return markdown;
  }

  let fenceMarker: string | null = null;
  let changed = false;
  const lines = markdown.split('\n');
  for (let i = 0; i < lines.length; i++) {
    const line = lines[i]!;
    const fence = advanceFence(line, fenceMarker);
    fenceMarker = fence.nextFence;
    if (fence.isFenceLine || fenceMarker !== null) {
      continue;
    }
    let wsLen = 0;
    let cols = 0;
    while (wsLen < line.length) {
      const code = line.charCodeAt(wsLen);
      if (code === 32) {
        cols += 1;
      } else if (code === 9) {
        cols += 4 - (cols % 4);
      } else {
        break;
      }
      wsLen += 1;
    }
    if (cols <= MAX_LIST_INDENT) {
      continue;
    }
    lines[i] = ' '.repeat(MAX_LIST_INDENT) + line.slice(wsLen);
    changed = true;
  }
  return changed ? lines.join('\n') : markdown;
}

export function capMarkdownNesting(markdown: string): string {
  return capListNesting(capBlockquoteNesting(markdown));
}

export function hasExcessiveMarkdownNesting(markdown: string): boolean {
  return capMarkdownNesting(markdown) !== markdown;
}
