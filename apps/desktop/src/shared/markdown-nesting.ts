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

type HtmlBlockEndKind = 'type1' | 'type2' | 'type3' | 'type4' | 'type5' | 'blank';

type HtmlBlockState = {
  endKind: HtmlBlockEndKind;
  scopeCol: number;
};

type LinkRefDefState =
  | { kind: 'label'; scopeCol: number }
  | { kind: 'afterColon'; scopeCol: number }
  | { kind: 'maybeTitle'; scopeCol: number }
  | { kind: 'title'; closeChar: number; scopeCol: number };

type ListFrame = {
  contentCol: number;
  isEmpty: boolean;
};

type ContainerState = {
  fence: FenceState | null;
  htmlBlock: HtmlBlockState | null;
  linkRefDef: LinkRefDefState | null;
  listIndentStack: ListFrame[];
  inParagraph: boolean;
};

type LineContext = {
  inFenceOrBlank: boolean;
  isIndentedCode: boolean;
  suppressList: boolean;
  wsLen: number;
  cols: number;
};

const HTML_TYPE1_OPEN_RE = /^<(?:pre|script|style|textarea)(?:[ \t>]|$)/i;
const HTML_TYPE1_CLOSE_RE = /<\/(?:pre|script|style|textarea)>/i;
const HTML_TYPE6_OPEN_RE =
  /^<\/?(?:address|article|aside|base|basefont|blockquote|body|caption|center|col|colgroup|dd|details|dialog|dir|div|dl|dt|fieldset|figcaption|figure|footer|form|frame|frameset|h[1-6]|head|header|hr|html|iframe|legend|li|link|main|menu|menuitem|nav|noframes|ol|optgroup|option|p|param|search|section|summary|table|tbody|td|tfoot|th|thead|title|tr|track|ul)(?:[ \t]|\/?>|$)/i;
const HTML_TYPE7_OPEN_RE =
  /^<(?:[A-Za-z][A-Za-z0-9-]*(?:[ \t]+[A-Za-z_:][A-Za-z0-9_.:-]*(?:[ \t]*=[ \t]*(?:[^\s"'=<>`]+|'[^']*'|"[^"]*"))?)*[ \t]*\/?|\/[A-Za-z][A-Za-z0-9-]*[ \t]*)>[ \t]*$/;
const ATX_HEADING_RE = /^#{1,6}(?:[ \t]|$)/;

function htmlBlockClosesOnLine(line: string, endKind: HtmlBlockEndKind): boolean {
  switch (endKind) {
    case 'type1':
      return HTML_TYPE1_CLOSE_RE.test(line);
    case 'type2':
      return line.includes('-->');
    case 'type3':
      return line.includes('?>');
    case 'type4':
      return line.includes('>');
    case 'type5':
      return line.includes(']]>');
    case 'blank':
      return false;
    default: {
      const _exhaustive: never = endKind;
      return _exhaustive;
    }
  }
}

function tryOpenHtmlBlock(
  line: string,
  wsLen: number,
  leadingCols: number,
  scopeCol: number,
  inParagraph: boolean,
): HtmlBlockState | null {
  if (leadingCols < scopeCol || leadingCols - scopeCol > 3 || wsLen >= line.length || line.charCodeAt(wsLen) !== 60) {
    return null;
  }
  const rest = line.slice(wsLen);
  if (HTML_TYPE1_OPEN_RE.test(rest)) {
    return { endKind: 'type1', scopeCol };
  }
  if (rest.startsWith('<!--')) {
    return { endKind: 'type2', scopeCol };
  }
  if (rest.startsWith('<?')) {
    return { endKind: 'type3', scopeCol };
  }
  if (rest.startsWith('<![CDATA[')) {
    return { endKind: 'type5', scopeCol };
  }
  if (rest.length >= 3 && rest.charCodeAt(1) === 33 && /[A-Za-z]/.test(rest[2]!)) {
    return { endKind: 'type4', scopeCol };
  }
  if (HTML_TYPE6_OPEN_RE.test(rest)) {
    return { endKind: 'blank', scopeCol };
  }
  if (!inParagraph && HTML_TYPE7_OPEN_RE.test(rest)) {
    return { endKind: 'blank', scopeCol };
  }
  return null;
}

function isThematicBreak(line: string, wsLen: number): boolean {
  if (wsLen >= line.length) {
    return false;
  }
  const marker = line.charCodeAt(wsLen);
  if (marker !== 45 && marker !== 42 && marker !== 95) {
    return false;
  }
  let count = 0;
  for (let i = wsLen; i < line.length; i += 1) {
    const code = line.charCodeAt(i);
    if (code === marker) {
      count += 1;
    } else if (code !== 32 && code !== 9) {
      return false;
    }
  }
  return count >= 3;
}

function findUnescapedChar(text: string, start: number, target: number): number {
  for (let i = start; i < text.length; i += 1) {
    const code = text.charCodeAt(i);
    if (code === 92 && i + 1 < text.length) {
      i += 1;
      continue;
    }
    if (code === target) {
      return i;
    }
  }
  return -1;
}

function titleCloseChar(openChar: number): number | null {
  if (openChar === 34 || openChar === 39) {
    return openChar;
  }
  if (openChar === 40) {
    return 41;
  }
  return null;
}

function parseLinkRefAfterColon(rest: string, scopeCol: number): LinkRefDefState | null {
  let pos = 0;
  while (pos < rest.length && (rest.charCodeAt(pos) === 32 || rest.charCodeAt(pos) === 9)) {
    pos += 1;
  }
  if (pos >= rest.length) {
    return { kind: 'afterColon', scopeCol };
  }
  // Skip link destination (`<...>` or non-whitespace token).
  if (rest.charCodeAt(pos) === 60) {
    const close = findUnescapedChar(rest, pos + 1, 62);
    pos = close === -1 ? rest.length : close + 1;
  } else {
    while (pos < rest.length && rest.charCodeAt(pos) !== 32 && rest.charCodeAt(pos) !== 9) {
      pos += 1;
    }
  }
  while (pos < rest.length && (rest.charCodeAt(pos) === 32 || rest.charCodeAt(pos) === 9)) {
    pos += 1;
  }
  if (pos >= rest.length) {
    return { kind: 'maybeTitle', scopeCol };
  }
  const closeChar = titleCloseChar(rest.charCodeAt(pos));
  if (closeChar === null) {
    return null;
  }
  if (findUnescapedChar(rest, pos + 1, closeChar) === -1) {
    return { kind: 'title', closeChar, scopeCol };
  }
  return null;
}

function tryOpenLinkRefDef(
  line: string,
  wsLen: number,
  leadingCols: number,
  scopeCol: number,
  inParagraph: boolean,
): LinkRefDefState | null {
  if (inParagraph || leadingCols < scopeCol || leadingCols - scopeCol > 3 || wsLen >= line.length) {
    return null;
  }
  if (line.charCodeAt(wsLen) !== 91) {
    return null;
  }
  const closeBracket = findUnescapedChar(line, wsLen + 1, 93);
  if (closeBracket === -1) {
    return { kind: 'label', scopeCol };
  }
  if (closeBracket + 1 >= line.length || line.charCodeAt(closeBracket + 1) !== 58) {
    return null;
  }
  return parseLinkRefAfterColon(line.slice(closeBracket + 2), scopeCol);
}

function advanceLinkRefDef(
  line: string,
  wsLen: number,
  leadingCols: number,
  activeContentCol: number,
  state: ContainerState,
): boolean {
  const ref = state.linkRefDef;
  if (ref === null) {
    return false;
  }
  if (leadingCols < ref.scopeCol) {
    state.linkRefDef = null;
    return false;
  }
  const rest = line.slice(wsLen);
  switch (ref.kind) {
    case 'maybeTitle': {
      if (leadingCols - activeContentCol <= 3 && rest.length > 0) {
        const closeChar = titleCloseChar(rest.charCodeAt(0));
        if (closeChar !== null) {
          state.linkRefDef =
            findUnescapedChar(rest, 1, closeChar) === -1 ? { kind: 'title', closeChar, scopeCol: ref.scopeCol } : null;
          return true;
        }
      }
      state.linkRefDef = null;
      return false;
    }
    case 'label': {
      const closeBracket = findUnescapedChar(rest, 0, 93);
      if (closeBracket !== -1) {
        state.linkRefDef =
          closeBracket + 1 < rest.length && rest.charCodeAt(closeBracket + 1) === 58
            ? parseLinkRefAfterColon(rest.slice(closeBracket + 2), ref.scopeCol)
            : null;
      }
      return true;
    }
    case 'afterColon': {
      state.linkRefDef = parseLinkRefAfterColon(rest, ref.scopeCol);
      return true;
    }
    case 'title': {
      if (findUnescapedChar(rest, 0, ref.closeChar) !== -1) {
        state.linkRefDef = null;
      }
      return true;
    }
    default: {
      const _exhaustive: never = ref;
      return _exhaustive;
    }
  }
}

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

function createContainerState(): ContainerState {
  return {
    fence: null,
    htmlBlock: null,
    linkRefDef: null,
    listIndentStack: [],
    inParagraph: false,
  };
}

/**
 * Parses leading list item markers on a non-indented-code line, pushes their
 * CommonMark §5.2 content columns onto `state.listIndentStack`, and updates
 * `state.inParagraph`.
 */
function pushListContentCols(line: string, wsLen: number, leadingCols: number, state: ContainerState): void {
  let pos = wsLen;
  let col = leadingCols;
  let pushed = 0;
  const len = line.length;
  while (pos < len && pushed < MAX_BLOCKQUOTE_DEPTH) {
    const code = line.charCodeAt(pos);
    let markerEnd = -1;
    let orderedStart: number | null = null;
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
          orderedStart = Number(line.slice(pos, d));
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
    // CommonMark §5.2: an empty list item or an ordered list not starting at 1
    // cannot interrupt a paragraph.
    if (pushed === 0 && state.inParagraph && (nextPos === len || (orderedStart !== null && orderedStart !== 1))) {
      break;
    }
    const wsCols = nextCol - afterMarkerCol;
    const isEmpty = nextPos === len;
    const contentCol = isEmpty || wsCols >= 5 ? afterMarkerCol + 1 : nextCol;
    state.listIndentStack.push({ contentCol, isEmpty });
    pushed += 1;
    if (isEmpty || wsCols >= 5) {
      pos = nextPos;
      break;
    }
    pos = nextPos;
    col = nextCol;
  }
  if (pos >= len) {
    state.inParagraph = false;
  } else {
    if (pushed > 0) {
      const innerScopeCol = state.listIndentStack[state.listIndentStack.length - 1]!.contentCol;
      const openedHtml = tryOpenHtmlBlock(line, pos, col, innerScopeCol, false);
      if (openedHtml !== null) {
        if (!htmlBlockClosesOnLine(line.slice(pos), openedHtml.endKind)) {
          state.htmlBlock = openedHtml;
        }
        state.inParagraph = false;
        return;
      }
      const openedLinkRef = tryOpenLinkRefDef(line, pos, col, innerScopeCol, false);
      if (openedLinkRef !== null) {
        state.linkRefDef = openedLinkRef;
        state.inParagraph = false;
        return;
      }
    }
    const rest = line.slice(pos);
    state.inParagraph = rest.charCodeAt(0) !== 62 && !ATX_HEADING_RE.test(rest);
  }
}

function advanceContainerState(line: string, state: ContainerState): LineContext {
  const { wsLen, cols } = measureLeadingWhitespace(line);
  if (wsLen === line.length) {
    state.inParagraph = false;
    state.linkRefDef = null;
    if (state.htmlBlock !== null && state.htmlBlock.endKind === 'blank') {
      state.htmlBlock = null;
    }
    // CommonMark §5.2: a list item can begin with at most one blank line.
    while (state.listIndentStack.length > 0 && state.listIndentStack[state.listIndentStack.length - 1]!.isEmpty) {
      state.listIndentStack.pop();
    }
    return { inFenceOrBlank: true, isIndentedCode: false, suppressList: true, wsLen, cols };
  }
  if (state.fence !== null && cols < state.fence.scopeCol) {
    state.fence = null;
  }
  if (state.fence !== null) {
    if (isClosingFence(line, wsLen, cols, state.fence)) {
      state.fence = null;
    }
    return { inFenceOrBlank: true, isIndentedCode: false, suppressList: true, wsLen, cols };
  }
  while (state.listIndentStack.length > 0 && state.listIndentStack[state.listIndentStack.length - 1]!.contentCol > cols) {
    state.listIndentStack.pop();
  }
  const activeFrame = state.listIndentStack.length > 0 ? state.listIndentStack[state.listIndentStack.length - 1]! : null;
  const activeContentCol = activeFrame ? activeFrame.contentCol : 0;
  if (activeFrame !== null) {
    activeFrame.isEmpty = false;
  }

  if (state.htmlBlock !== null && cols < state.htmlBlock.scopeCol) {
    state.htmlBlock = null;
  }
  if (state.htmlBlock !== null) {
    if (htmlBlockClosesOnLine(line, state.htmlBlock.endKind)) {
      state.htmlBlock = null;
    }
    state.inParagraph = false;
    return { inFenceOrBlank: false, isIndentedCode: false, suppressList: true, wsLen, cols };
  }

  if (advanceLinkRefDef(line, wsLen, cols, activeContentCol, state)) {
    state.inParagraph = false;
    return { inFenceOrBlank: false, isIndentedCode: false, suppressList: true, wsLen, cols };
  }

  const openedHtml = tryOpenHtmlBlock(line, wsLen, cols, activeContentCol, state.inParagraph);
  if (openedHtml !== null) {
    state.inParagraph = false;
    if (!htmlBlockClosesOnLine(line, openedHtml.endKind)) {
      state.htmlBlock = openedHtml;
    }
    return { inFenceOrBlank: false, isIndentedCode: false, suppressList: true, wsLen, cols };
  }

  const openedFence = tryOpenFence(line, wsLen, cols, activeContentCol);
  if (openedFence !== null) {
    state.fence = openedFence;
    state.inParagraph = false;
    return { inFenceOrBlank: true, isIndentedCode: false, suppressList: true, wsLen, cols };
  }

  const openedLinkRef = tryOpenLinkRefDef(line, wsLen, cols, activeContentCol, state.inParagraph);
  if (openedLinkRef !== null) {
    state.linkRefDef = openedLinkRef;
    state.inParagraph = false;
    return { inFenceOrBlank: false, isIndentedCode: false, suppressList: true, wsLen, cols };
  }

  if (!state.inParagraph && cols >= activeContentCol + 4) {
    return { inFenceOrBlank: false, isIndentedCode: true, suppressList: true, wsLen, cols };
  }

  if (cols - activeContentCol <= 3 && isThematicBreak(line, wsLen)) {
    state.inParagraph = false;
    return { inFenceOrBlank: false, isIndentedCode: false, suppressList: true, wsLen, cols };
  }

  return { inFenceOrBlank: false, isIndentedCode: false, suppressList: false, wsLen, cols };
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

  const state = createContainerState();
  let changed = false;
  const parts = markdown.split(LINE_SPLIT_RE);
  for (let i = 0; i < parts.length; i += 2) {
    const line = parts[i]!;
    const ctx = advanceContainerState(line, state);
    if (ctx.inFenceOrBlank || ctx.isIndentedCode) {
      continue;
    }
    const capped = capLineContainerPrefix(line);
    if (!ctx.suppressList) {
      pushListContentCols(capped, ctx.wsLen, ctx.cols, state);
    }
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

  const state = createContainerState();
  let changed = false;
  const parts = markdown.split(LINE_SPLIT_RE);
  for (let i = 0; i < parts.length; i += 2) {
    const line = parts[i]!;
    const ctx = advanceContainerState(line, state);
    if (ctx.inFenceOrBlank) {
      continue;
    }
    if (!ctx.suppressList) {
      pushListContentCols(line, ctx.wsLen, ctx.cols, state);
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
  // Clamp list indentation first so lines demoted from >MAX_LIST_INDENT (indented code)
  // back into active list content columns still get their container prefixes capped.
  return capBlockquoteNesting(capListNesting(markdown));
}

export function hasExcessiveMarkdownNesting(markdown: string): boolean {
  return capMarkdownNesting(markdown) !== markdown;
}
