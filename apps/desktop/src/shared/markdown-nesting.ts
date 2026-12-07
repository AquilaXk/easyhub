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

const LINE_SPLIT_RE = /(\r\n|\r|\n)/;

type FenceState = {
  marker: string;
  // Minimum leading column required for subsequent non-blank lines to stay inside this fence
  // (0 for top-level fences, enclosing list item content column for list-scoped fences).
  scopeCol: number;
};

type ContainerState = {
  fence: FenceState | null;
  listIndentStack: number[];
};

type LineContext = {
  inFenceOrBlank: boolean;
  isIndentedCode: boolean;
  wsLen: number;
  cols: number;
};

function measureLeadingWhitespace(line: string): { wsLen: number; cols: number } {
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
  return { wsLen, cols };
}

function isClosingFence(line: string, wsLen: number, leadingCols: number, fence: FenceState): boolean {
  if (leadingCols < fence.scopeCol || leadingCols - fence.scopeCol > 3) {
    return false;
  }
  const fenceChar = fence.marker.charCodeAt(0);
  let pos = wsLen;
  let count = 0;
  while (pos < line.length && line.charCodeAt(pos) === fenceChar) {
    count += 1;
    pos += 1;
  }
  if (count < fence.marker.length) {
    return false;
  }
  while (pos < line.length) {
    const code = line.charCodeAt(pos);
    if (code !== 32 && code !== 9) {
      return false;
    }
    pos += 1;
  }
  return true;
}

function tryOpenFence(line: string, wsLen: number, leadingCols: number, scopeCol: number): FenceState | null {
  if (leadingCols < scopeCol || leadingCols - scopeCol > 3 || wsLen >= line.length) {
    return null;
  }
  const ch = line.charCodeAt(wsLen);
  if (ch !== 96 && ch !== 126) {
    return null;
  }
  let pos = wsLen;
  while (pos < line.length && line.charCodeAt(pos) === ch) {
    pos += 1;
  }
  if (pos - wsLen < 3) {
    return null;
  }
  // CommonMark §4.5: a backtick fence's info string cannot contain backticks;
  // otherwise the line is ordinary inline code, not an opening fence.
  if (ch === 96 && line.indexOf('`', pos) !== -1) {
    return null;
  }
  return { marker: line.slice(wsLen, pos), scopeCol };
}

/**
 * Parses leading list item markers on a non-indented-code line and pushes their
 * CommonMark §5.2 content columns onto `listIndentStack`.
 */
function pushListContentCols(line: string, wsLen: number, leadingCols: number, listIndentStack: number[]): void {
  let pos = wsLen;
  let col = leadingCols;
  let pushed = 0;
  const len = line.length;
  while (pos < len && pushed < MAX_BLOCKQUOTE_DEPTH) {
    const code = line.charCodeAt(pos);
    let markerEnd = -1;
    if (code === 45 || code === 42 || code === 43) {
      if (pos + 1 === len || line.charCodeAt(pos + 1) === 32 || line.charCodeAt(pos + 1) === 9) {
        markerEnd = pos + 1;
      }
    } else if (code >= 48 && code <= 57) {
      let d = pos;
      while (d < len && d - pos < 9 && line.charCodeAt(d) >= 48 && line.charCodeAt(d) <= 57) {
        d += 1;
      }
      if (d < len && (line.charCodeAt(d) === 46 || line.charCodeAt(d) === 41)) {
        if (d + 1 === len || line.charCodeAt(d + 1) === 32 || line.charCodeAt(d + 1) === 9) {
          markerEnd = d + 1;
        }
      }
    }
    if (markerEnd === -1) {
      break;
    }
    const afterMarkerCol = col + (markerEnd - pos);
    let nextPos = markerEnd;
    let nextCol = afterMarkerCol;
    while (nextPos < len) {
      const ws = line.charCodeAt(nextPos);
      if (ws === 32) {
        nextCol += 1;
      } else if (ws === 9) {
        nextCol += 4 - (nextCol % 4);
      } else {
        break;
      }
      nextPos += 1;
    }
    const wsCols = nextCol - afterMarkerCol;
    const contentCol = nextPos === len || wsCols >= 5 ? afterMarkerCol + 1 : nextCol;
    listIndentStack.push(contentCol);
    pushed += 1;
    if (nextPos === len || wsCols >= 5) {
      break;
    }
    pos = nextPos;
    col = nextCol;
  }
}

function advanceContainerState(line: string, state: ContainerState): LineContext {
  const { wsLen, cols } = measureLeadingWhitespace(line);
  if (wsLen === line.length) {
    return { inFenceOrBlank: true, isIndentedCode: false, wsLen, cols };
  }
  if (state.fence !== null && cols < state.fence.scopeCol) {
    state.fence = null;
  }
  if (state.fence !== null) {
    if (isClosingFence(line, wsLen, cols, state.fence)) {
      state.fence = null;
    }
    return { inFenceOrBlank: true, isIndentedCode: false, wsLen, cols };
  }
  while (state.listIndentStack.length > 0 && state.listIndentStack[state.listIndentStack.length - 1]! > cols) {
    state.listIndentStack.pop();
  }
  const activeContentCol = state.listIndentStack.length > 0 ? state.listIndentStack[state.listIndentStack.length - 1]! : 0;
  const opened = tryOpenFence(line, wsLen, cols, activeContentCol);
  if (opened !== null) {
    state.fence = opened;
    return { inFenceOrBlank: true, isIndentedCode: false, wsLen, cols };
  }
  return { inFenceOrBlank: false, isIndentedCode: cols >= activeContentCol + 4, wsLen, cols };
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

  const state: ContainerState = { fence: null, listIndentStack: [] };
  let changed = false;
  const parts = markdown.split(LINE_SPLIT_RE);
  for (let i = 0; i < parts.length; i += 2) {
    const line = parts[i]!;
    const ctx = advanceContainerState(line, state);
    if (ctx.inFenceOrBlank || ctx.isIndentedCode) {
      continue;
    }
    const capped = capLineContainerPrefix(line);
    pushListContentCols(capped, ctx.wsLen, ctx.cols, state.listIndentStack);
    if (capped !== line) {
      parts[i] = capped;
      changed = true;
    }
  }
  return changed ? parts.join('') : markdown;
}

export function capListNesting(markdown: string): string {
  if (markdown.length <= MAX_LIST_INDENT / 4) {
    return markdown;
  }

  const state: ContainerState = { fence: null, listIndentStack: [] };
  let changed = false;
  const parts = markdown.split(LINE_SPLIT_RE);
  for (let i = 0; i < parts.length; i += 2) {
    const line = parts[i]!;
    const ctx = advanceContainerState(line, state);
    if (ctx.inFenceOrBlank) {
      continue;
    }
    if (!ctx.isIndentedCode) {
      pushListContentCols(line, ctx.wsLen, ctx.cols, state.listIndentStack);
    }
    if (ctx.cols <= MAX_LIST_INDENT) {
      continue;
    }
    parts[i] = ' '.repeat(MAX_LIST_INDENT) + line.slice(ctx.wsLen);
    changed = true;
  }
  return changed ? parts.join('') : markdown;
}

export function capMarkdownNesting(markdown: string): string {
  return capListNesting(capBlockquoteNesting(markdown));
}

export function hasExcessiveMarkdownNesting(markdown: string): boolean {
  return capMarkdownNesting(markdown) !== markdown;
}
