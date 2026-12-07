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

type HtmlType1Tag = 'pre' | 'script' | 'style' | 'textarea';

type HtmlBlockEndKind = HtmlType1Tag | 'type2' | 'type3' | 'type4' | 'type5' | 'blank';

type LinkRefLineKind = 'none' | 'ambiguous' | 'maybeTitle' | 'complete';

type ClosingFenceKind = 'none' | 'exact' | 'tab';

type SafeScanState = {
  // Part index of the matching closing fence for the active verified top-level fence, or -1.
  safeFenceClosePart: number;
  // Once any fence-like delimiter appears in an ambiguous, nested, or unclosed position,
  // `remark-parse` and `marked` can diverge on fence parity; never exempt later fences.
  fenceTainted: boolean;
  htmlBlockEndKind: HtmlBlockEndKind | null;
  inAmbiguousLinkRef: boolean;
  maybeLinkRefTitle: boolean;
  inList: boolean;
  listSawBlank: boolean;
  inParagraph: boolean;
};

type LineContext = {
  inSafeFence: boolean;
  isSafeIndentedCode: boolean;
  isBlank: boolean;
  wsLen: number;
  cols: number;
};

const HTML_TYPE1_OPEN_RE = /^<(pre|script|style|textarea)(?:[ \t>]|$)/i;
const HTML_TYPE1_CLOSE_RE = /<\/(?:pre|script|style|textarea)>/i;
const HTML_TYPE1_OWN_CLOSE_RE: Record<HtmlType1Tag, RegExp> = {
  pre: /<\/pre>/i,
  script: /<\/script>/i,
  style: /<\/style>/i,
  textarea: /<\/textarea>/i,
};
const HTML_TYPE6_OPEN_RE =
  /^<\/?(?:address|article|aside|base|basefont|blockquote|body|caption|center|col|colgroup|dd|details|dialog|dir|div|dl|dt|fieldset|figcaption|figure|footer|form|frame|frameset|h[1-6]|head|header|hr|html|iframe|legend|li|link|main|menu|menuitem|nav|noframes|ol|optgroup|option|p|param|search|section|summary|table|tbody|td|tfoot|th|thead|title|tr|track|ul)(?:[ \t]|\/?>|$)/i;
const HTML_TYPE7_OPEN_RE =
  /^<(?:[A-Za-z][A-Za-z0-9-]*(?:[ \t]+[A-Za-z_:][A-Za-z0-9_.:-]*(?:[ \t]*=[ \t]*(?:[^\s"'=<>`]+|'[^']*'|"[^"]*"))?)*[ \t]*\/?|\/[A-Za-z][A-Za-z0-9-]*[ \t]*)>[ \t]*$/;
const ATX_HEADING_RE = /^#{1,6}(?:[ \t]|$)/;

function htmlBlockLineStatus(line: string, endKind: HtmlBlockEndKind): { closes: boolean; diverges: boolean } {
  switch (endKind) {
    case 'pre':
    case 'script':
    case 'style':
    case 'textarea': {
      if (HTML_TYPE1_OWN_CLOSE_RE[endKind].test(line)) {
        return { closes: true, diverges: false };
      }
      // CommonMark closes any Type 1 HTML block on any `</pre|script|style|textarea>`, whereas
      // `marked` only closes on the matching tag; treat a mismatched closer as a parser divergence.
      return { closes: false, diverges: HTML_TYPE1_CLOSE_RE.test(line) };
    }
    case 'type2':
      return { closes: line.includes('-->'), diverges: false };
    case 'type3':
      return { closes: line.includes('?>'), diverges: false };
    case 'type4':
      return { closes: line.includes('>'), diverges: false };
    case 'type5':
      return { closes: line.includes(']]>'), diverges: false };
    case 'blank':
      return { closes: false, diverges: false };
    default: {
      const _exhaustive: never = endKind;
      return _exhaustive;
    }
  }
}

function tryOpenHtmlBlock(line: string, wsLen: number, leadingCols: number): HtmlBlockEndKind | null {
  if (leadingCols > 3 || wsLen >= line.length || line.charCodeAt(wsLen) !== 60) {
    return null;
  }
  const rest = line.slice(wsLen);
  const type1Match = HTML_TYPE1_OPEN_RE.exec(rest);
  if (type1Match !== null) {
    const tag = type1Match[1]!.toLowerCase();
    if (tag === 'pre' || tag === 'script' || tag === 'style' || tag === 'textarea') {
      return tag;
    }
  }
  if (rest.startsWith('<!--')) {
    return 'type2';
  }
  if (rest.startsWith('<?')) {
    return 'type3';
  }
  if (rest.startsWith('<![CDATA[')) {
    return 'type5';
  }
  if (rest.length >= 3 && rest.charCodeAt(1) === 33 && /[A-Za-z]/.test(rest[2]!)) {
    return 'type4';
  }
  if (HTML_TYPE6_OPEN_RE.test(rest) || HTML_TYPE7_OPEN_RE.test(rest)) {
    return 'blank';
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

function classifyLinkRefLine(line: string, wsLen: number, leadingCols: number): LinkRefLineKind {
  if (leadingCols > 3 || wsLen >= line.length || line.charCodeAt(wsLen) !== 91) {
    return 'none';
  }
  const closeBracket = findUnescapedChar(line, wsLen + 1, 93);
  if (closeBracket === -1) {
    return 'ambiguous';
  }
  if (closeBracket + 1 >= line.length || line.charCodeAt(closeBracket + 1) !== 58) {
    return 'none';
  }
  let pos = closeBracket + 2;
  while (pos < line.length && (line.charCodeAt(pos) === 32 || line.charCodeAt(pos) === 9)) {
    pos += 1;
  }
  if (pos >= line.length) {
    return 'ambiguous';
  }
  if (line.charCodeAt(pos) === 60) {
    const closeAngle = findUnescapedChar(line, pos + 1, 62);
    if (closeAngle === -1) {
      return 'ambiguous';
    }
    pos = closeAngle + 1;
  } else {
    while (pos < line.length && line.charCodeAt(pos) !== 32 && line.charCodeAt(pos) !== 9) {
      pos += 1;
    }
  }
  while (pos < line.length && (line.charCodeAt(pos) === 32 || line.charCodeAt(pos) === 9)) {
    pos += 1;
  }
  if (pos >= line.length) {
    return 'maybeTitle';
  }
  const closeChar = titleCloseChar(line.charCodeAt(pos));
  if (closeChar === null) {
    return 'none';
  }
  const closeTitle = findUnescapedChar(line, pos + 1, closeChar);
  if (closeTitle === -1) {
    return 'ambiguous';
  }
  pos = closeTitle + 1;
  while (pos < line.length && (line.charCodeAt(pos) === 32 || line.charCodeAt(pos) === 9)) {
    pos += 1;
  }
  return pos >= line.length ? 'complete' : 'none';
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

function matchListMarkerEnd(line: string, pos: number): number {
  const len = line.length;
  if (pos >= len) {
    return -1;
  }
  const code = line.charCodeAt(pos);
  if (code === 45 || code === 42 || code === 43) {
    if (pos + 1 === len || line.charCodeAt(pos + 1) === 32 || line.charCodeAt(pos + 1) === 9) {
      return pos + 1;
    }
    return -1;
  }
  if (code >= 48 && code <= 57) {
    let d = pos;
    while (d < len && d - pos < 9 && line.charCodeAt(d) >= 48 && line.charCodeAt(d) <= 57) {
      d += 1;
    }
    if (d < len && (line.charCodeAt(d) === 46 || line.charCodeAt(d) === 41)) {
      if (d + 1 === len || line.charCodeAt(d + 1) === 32 || line.charCodeAt(d + 1) === 9) {
        return d + 1;
      }
    }
  }
  return -1;
}

function startsWithFenceRun(line: string, pos: number): boolean {
  if (pos + 2 >= line.length) {
    return false;
  }
  const ch = line.charCodeAt(pos);
  if (ch !== 96 && ch !== 126) {
    return false;
  }
  return line.charCodeAt(pos + 1) === ch && line.charCodeAt(pos + 2) === ch;
}

function lineHasFenceDelimiter(line: string, wsLen: number): boolean {
  if (startsWithFenceRun(line, wsLen)) {
    return true;
  }
  let pos = wsLen;
  let markers = 0;
  const len = line.length;
  while (pos < len && markers < MAX_BLOCKQUOTE_DEPTH) {
    while (pos < len && (line.charCodeAt(pos) === 32 || line.charCodeAt(pos) === 9)) {
      pos += 1;
    }
    if (pos >= len) {
      return false;
    }
    if (startsWithFenceRun(line, pos)) {
      return true;
    }
    if (line.charCodeAt(pos) === 62) {
      pos += 1;
      markers += 1;
      continue;
    }
    const listEnd = matchListMarkerEnd(line, pos);
    if (listEnd !== -1) {
      pos = listEnd;
      markers += 1;
      continue;
    }
    return false;
  }
  return false;
}

function tryParseOpeningFence(line: string, wsLen: number, leadingCols: number): { ch: number; len: number } | null {
  if (leadingCols > 3 || wsLen >= line.length) {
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
  const runLen = pos - wsLen;
  if (runLen < 3) {
    return null;
  }
  // CommonMark §4.5: a backtick fence's info string cannot contain backticks.
  if (ch === 96 && line.indexOf('`', pos) !== -1) {
    return null;
  }
  return { ch, len: runLen };
}

function classifyClosingFenceLine(line: string, fenceChar: number, minLen: number): ClosingFenceKind {
  const { wsLen, cols } = measureLeadingWhitespace(line);
  if (cols > 3 || wsLen >= line.length) {
    return 'none';
  }
  let pos = wsLen;
  let count = 0;
  while (pos < line.length && line.charCodeAt(pos) === fenceChar) {
    count += 1;
    pos += 1;
  }
  if (count < minLen) {
    return 'none';
  }
  let hasTrailingTab = false;
  while (pos < line.length) {
    const code = line.charCodeAt(pos);
    if (code === 9) {
      hasTrailingTab = true;
    } else if (code !== 32) {
      return 'none';
    }
    pos += 1;
  }
  return hasTrailingTab ? 'tab' : 'exact';
}

function findClosingFencePart(parts: readonly string[], openPartIdx: number, fenceChar: number, minLen: number): number {
  for (let j = openPartIdx + 2; j < parts.length; j += 2) {
    const status = classifyClosingFenceLine(parts[j]!, fenceChar, minLen);
    if (status === 'exact') {
      return j;
    }
    if (status === 'tab') {
      // CommonMark closes a fence on trailing tabs whereas `marked` only accepts trailing spaces;
      // refuse to exempt this fence so parser divergence cannot leave deep nesting uncapped.
      return -1;
    }
  }
  return -1;
}

function createSafeScanState(): SafeScanState {
  return {
    safeFenceClosePart: -1,
    fenceTainted: false,
    htmlBlockEndKind: null,
    inAmbiguousLinkRef: false,
    maybeLinkRefTitle: false,
    inList: false,
    listSawBlank: false,
    inParagraph: false,
  };
}

function maybeTerminateListAtCol0(state: SafeScanState, cols: number): void {
  // Only clear `inList` after an intervening blank line so lazy continuations inside a list
  // (including link references or HTML blocks) cannot expose subsequent 4-space lines as safe code.
  if (cols === 0 && !state.inParagraph && state.listSawBlank) {
    state.inList = false;
    state.listSawBlank = false;
  }
}

function advanceSafeScanState(parts: readonly string[], partIdx: number, state: SafeScanState): LineContext {
  const line = parts[partIdx]!;
  const { wsLen, cols } = measureLeadingWhitespace(line);

  if (state.safeFenceClosePart !== -1) {
    if (partIdx === state.safeFenceClosePart) {
      state.safeFenceClosePart = -1;
      state.inParagraph = false;
    }
    return { inSafeFence: true, isSafeIndentedCode: false, isBlank: false, wsLen, cols };
  }

  if (wsLen === line.length) {
    state.inParagraph = false;
    state.inAmbiguousLinkRef = false;
    state.maybeLinkRefTitle = false;
    if (state.inList) {
      state.listSawBlank = true;
    }
    if (state.htmlBlockEndKind === 'blank') {
      state.htmlBlockEndKind = null;
    }
    return { inSafeFence: false, isSafeIndentedCode: false, isBlank: true, wsLen, cols };
  }

  if (state.inList && cols > 0) {
    state.listSawBlank = false;
  }

  const wasMaybeTitle = state.maybeLinkRefTitle;
  state.maybeLinkRefTitle = false;

  if (state.htmlBlockEndKind !== null) {
    if (!state.fenceTainted && lineHasFenceDelimiter(line, wsLen)) {
      state.fenceTainted = true;
    }
    const status = htmlBlockLineStatus(line, state.htmlBlockEndKind);
    if (status.diverges) {
      state.fenceTainted = true;
    }
    if (status.closes) {
      state.htmlBlockEndKind = null;
    }
    state.inParagraph = state.inParagraph || state.htmlBlockEndKind === 'blank';
    return { inSafeFence: false, isSafeIndentedCode: false, isBlank: false, wsLen, cols };
  }

  if (wasMaybeTitle && titleCloseChar(line.charCodeAt(wsLen)) !== null) {
    state.inAmbiguousLinkRef = true;
  }

  const openingFence = tryParseOpeningFence(line, wsLen, cols);
  if (openingFence !== null) {
    const eligible = !state.fenceTainted && !state.inAmbiguousLinkRef && (cols === 0 || !state.inList);
    if (eligible) {
      const closePart = findClosingFencePart(parts, partIdx, openingFence.ch, openingFence.len);
      if (closePart !== -1) {
        state.safeFenceClosePart = closePart;
        if (cols === 0) {
          state.inList = false;
          state.listSawBlank = false;
        }
        state.inParagraph = false;
        return { inSafeFence: true, isSafeIndentedCode: false, isBlank: false, wsLen, cols };
      }
    }
    // Unclosed, nested, or ambiguous fence: remark-parse and marked may now disagree on fence parity.
    state.fenceTainted = true;
  } else if (!state.fenceTainted && lineHasFenceDelimiter(line, wsLen)) {
    state.fenceTainted = true;
  }

  const openedHtml = tryOpenHtmlBlock(line, wsLen, cols);
  if (openedHtml !== null) {
    const status = htmlBlockLineStatus(line, openedHtml);
    if (status.diverges) {
      state.fenceTainted = true;
    }
    if (!status.closes) {
      state.htmlBlockEndKind = openedHtml;
    }
    maybeTerminateListAtCol0(state, cols);
    state.inParagraph = state.inParagraph || openedHtml === 'blank';
    return { inSafeFence: false, isSafeIndentedCode: false, isBlank: false, wsLen, cols };
  }

  if (!state.inParagraph && !state.inList && !state.inAmbiguousLinkRef && cols >= 4) {
    return { inSafeFence: false, isSafeIndentedCode: true, isBlank: false, wsLen, cols };
  }

  if (cols <= 3 && isThematicBreak(line, wsLen)) {
    maybeTerminateListAtCol0(state, cols);
    state.inParagraph = false;
    return { inSafeFence: false, isSafeIndentedCode: false, isBlank: false, wsLen, cols };
  }

  // CommonMark §4.7: a link reference definition cannot interrupt a paragraph.
  if (!state.inParagraph) {
    const linkRefKind = classifyLinkRefLine(line, wsLen, cols);
    if (linkRefKind !== 'none') {
      maybeTerminateListAtCol0(state, cols);
      switch (linkRefKind) {
        case 'ambiguous':
          state.inAmbiguousLinkRef = true;
          state.inParagraph = true;
          break;
        case 'maybeTitle':
          state.maybeLinkRefTitle = true;
          state.inParagraph = false;
          break;
        case 'complete':
          state.inParagraph = false;
          break;
        default: {
          const _exhaustive: never = linkRefKind;
          return _exhaustive;
        }
      }
      return { inSafeFence: false, isSafeIndentedCode: false, isBlank: false, wsLen, cols };
    }
  }

  if (matchListMarkerEnd(line, wsLen) !== -1) {
    state.inList = true;
    state.listSawBlank = false;
    state.inParagraph = true;
  } else {
    maybeTerminateListAtCol0(state, cols);
    const rest = line.slice(wsLen);
    state.inParagraph = !(cols <= 3 && ATX_HEADING_RE.test(rest));
  }

  return { inSafeFence: false, isSafeIndentedCode: false, isBlank: false, wsLen, cols };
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
    const nextPos = code === 62 ? pos + 1 : matchListMarkerEnd(line, pos);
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

/**
 * Caps leading indentation before content and any indentation following leading
 * blockquote (`>`) markers so nested lists inside blockquotes cannot exceed
 * `MAX_LIST_INDENT` columns.
 */
function capLineIndentation(line: string, wsLen: number, cols: number): string {
  const len = line.length;
  let out = '';
  let changed = false;

  if (cols > MAX_LIST_INDENT) {
    out = ' '.repeat(MAX_LIST_INDENT);
    changed = true;
  }

  let pos = wsLen;
  if (pos >= len || line.charCodeAt(pos) !== 62) {
    return changed ? out + line.slice(wsLen) : line;
  }

  let copiedUpTo = changed ? wsLen : 0;
  while (pos < len && line.charCodeAt(pos) === 62) {
    pos += 1;
    const wsStart = pos;
    let runCols = 0;
    while (pos < len) {
      const code = line.charCodeAt(pos);
      if (code === 32) {
        runCols += 1;
      } else if (code === 9) {
        runCols += 4 - (runCols % 4);
      } else {
        break;
      }
      pos += 1;
    }
    if (runCols > MAX_LIST_INDENT) {
      out += line.slice(copiedUpTo, wsStart) + ' '.repeat(MAX_LIST_INDENT);
      copiedUpTo = pos;
      changed = true;
    }
  }

  if (!changed) {
    return line;
  }
  return out + line.slice(copiedUpTo);
}

export function capBlockquoteNesting(markdown: string): string {
  if (markdown.length <= MAX_BLOCKQUOTE_DEPTH) {
    return markdown;
  }

  const state = createSafeScanState();
  let changed = false;
  const parts = markdown.split(LINE_SPLIT_RE);
  for (let i = 0; i < parts.length; i += 2) {
    const line = parts[i]!;
    const ctx = advanceSafeScanState(parts, i, state);
    if (ctx.inSafeFence || ctx.isSafeIndentedCode || ctx.isBlank) {
      continue;
    }
    const capped = capLineContainerPrefix(line);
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

  const state = createSafeScanState();
  let changed = false;
  const parts = markdown.split(LINE_SPLIT_RE);
  for (let i = 0; i < parts.length; i += 2) {
    const line = parts[i]!;
    const ctx = advanceSafeScanState(parts, i, state);
    if (ctx.inSafeFence || ctx.isBlank) {
      continue;
    }
    const capped = capLineIndentation(line, ctx.wsLen, ctx.cols);
    if (capped !== line) {
      parts[i] = capped;
      changed = true;
    }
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
