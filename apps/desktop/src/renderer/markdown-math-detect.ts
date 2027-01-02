const FENCED_MATH_RE = /(?:^|\n)[ \t]*(?:(?:>[ \t]*|(?:[-*+]|\d+[.)])[ \t]+))*(?:`{3,}|~{3,})[ \t]*math(?:\s|$)/;

const FENCE_OPEN_RE = /^[ \t]*(?:(?:>[ \t]*|(?:[-*+]|\d+[.)])[ \t]+))*(`{3,}|~{3,})/;
const ASCII_WORD_CHAR = /[A-Za-z0-9_]/;
const CLOSING_FORBIDDEN_NEXT = /[A-Za-z0-9_{]/;
const PURE_CURRENCY_OR_NUMBER_RE =
  /^\d[\d,]*(?:\.\d+)?(?:\s*(?:[%kKmMbBtT]|USD|EUR|GBP|CAD|AUD|KRW|JPY|CNY|CHF|INR|SGD|HKD|\/(?:mo|yr|hr|day|week|month|year)))?$/i;
const SHELL_BRACE_RE = /^\{[A-Za-z_][A-Za-z0-9_:-]*\}/;
const SHELL_UPPER_IDENT_RE = /^[A-Z][A-Z0-9_]{1,}$/;
const SHELL_SPECIAL_VAR_RE = /^[?@#*$!0-9]$/;
const SNAKE_IDENT_RE = /^[A-Za-z][A-Za-z0-9]*(?:_[A-Za-z0-9]{2,})+$/;
const SHELL_PATH_PREFIX_RE = /^(?:[A-Z][A-Z0-9_]{1,}|\{[A-Za-z_][A-Za-z0-9_:-]*\})[/:\\]/;
const CURRENCY_PROSE_LEAD_RE =
  /^\d[\d,]*(?:\.\d+)?(?:,\s+|\s+(?:to|or|and|per|for|each|more|less|off|in|at|of|from|up)\b)/i;
const DANGLING_TRAIL_RE = /[+\-*/=<>:,;]$/;
const SINGLE_LETTER_OR_SYMBOL_RE = /^(?:[A-Za-z]|[α-ωΑ-Ωπ∞∑∫√±×÷≤≥≠≈∈∉⊂⊃∪∩∀∃∂∇])$/;
const TEX_COMMAND_RE = /\\(?:[A-Za-z]+|[{}_^%#&$|!,:; ])/;
const MATH_OPERATOR_RE = /[=<>+\-*/×÷±≤≥≠≈∈∉⊂⊃∪∩∀∃∂∇∑∏∫√^]/;
const SIMPLE_CALL_RE = /^[A-Za-z][A-Za-z0-9]?\([^()\n]+\)$/;
const ABS_NORM_RE = /^\|[^|\n]+\|$/;
const FACTORIAL_RE = /^[A-Za-z0-9]+!$/;
const COEFF_VAR_RE = /^-?\d+(?:\.\d+)?[A-Za-z]$/;
const MULTI_WORD_PROSE_RE = /\b[A-Za-z]{3,}\s+[A-Za-z]{3,}\s+[A-Za-z]{3,}\b/;

const MAX_INLINE_MATH_LENGTH = 512;

export interface InlineMathSpan {
  /** Index of opening `$` in the scanned string. */
  start: number;
  /** Index immediately after closing `$` in the scanned string. */
  end: number;
  /** Math expression between the single `$` delimiters. */
  value: string;
}

function isEscaped(text: string, index: number): boolean {
  let slashes = 0;
  for (let cursor = index - 1; cursor >= 0 && text[cursor] === '\\'; cursor -= 1) slashes += 1;
  return slashes % 2 === 1;
}

/** True when `expr` (between unescaped single `$...$` delimiters) is plausible
 *  inline TeX math rather than currency (`$5`, `$10.50`, `$1,000`, `$5 and $10`)
 *  or shell variable expansion (`$HOME`, `$PATH`, `${VAR}`, `$1`). */
export function isLikelySingleDollarMath(expr: string): boolean {
  if (!expr || expr.length > MAX_INLINE_MATH_LENGTH) return false;
  if (/^\s|\s$/.test(expr)) return false;
  if (PURE_CURRENCY_OR_NUMBER_RE.test(expr)) return false;
  if (SHELL_BRACE_RE.test(expr)) return false;
  if (SHELL_UPPER_IDENT_RE.test(expr)) return false;
  if (SHELL_SPECIAL_VAR_RE.test(expr)) return false;
  if (SHELL_PATH_PREFIX_RE.test(expr)) return false;
  if (CURRENCY_PROSE_LEAD_RE.test(expr)) return false;
  if (DANGLING_TRAIL_RE.test(expr)) return false;

  if (SINGLE_LETTER_OR_SYMBOL_RE.test(expr)) return true;
  if (TEX_COMMAND_RE.test(expr)) return true;
  if (COEFF_VAR_RE.test(expr) || SIMPLE_CALL_RE.test(expr) || ABS_NORM_RE.test(expr) || FACTORIAL_RE.test(expr)) {
    return true;
  }
  if (/[_^]/.test(expr) && !SNAKE_IDENT_RE.test(expr) && !SHELL_UPPER_IDENT_RE.test(expr)) {
    return true;
  }
  if (MATH_OPERATOR_RE.test(expr)) {
    if (MULTI_WORD_PROSE_RE.test(expr)) return false;
    return true;
  }
  return false;
}

/** Finds validated single-dollar inline math spans `$...$` inside a single
 *  prose text node (already outside code spans and fenced code blocks).
 *  `isSourceEscaped` optionally tells whether a `$` at index `i` was
 *  backslash-escaped in the original markdown source before CommonMark decoding. */
export function findSingleDollarMathSpans(
  text: string,
  isSourceEscaped?: (index: number) => boolean
): InlineMathSpan[] {
  if (!text?.includes('$')) return [];
  const spans: InlineMathSpan[] = [];
  const len = text.length;
  let i = 0;

  while (i < len) {
    if (text[i] !== '$') {
      i += 1;
      continue;
    }
    // Skip double-or-more dollar runs (`$$...$$`).
    if (text[i + 1] === '$') {
      while (i < len && text[i] === '$') i += 1;
      continue;
    }
    if ((i > 0 && text[i - 1] === '$') || isEscaped(text, i) || isSourceEscaped?.(i)) {
      i += 1;
      continue;
    }
    // Reject currency prefixes like US$5 or word-glued openers like foo$x$.
    if (i > 0 && ASCII_WORD_CHAR.test(text[i - 1])) {
      i += 1;
      continue;
    }
    const nextChar = text[i + 1];
    if (!nextChar || nextChar === '$' || /\s/.test(nextChar)) {
      i += 1;
      continue;
    }

    // Scan forward on the same line to the first unescaped single `$`.
    let close = -1;
    for (let j = i + 1; j < len && j - i - 1 <= MAX_INLINE_MATH_LENGTH; j += 1) {
      const ch = text[j];
      if (ch === '\n' || ch === '\r') break;
      if (ch !== '$') continue;
      if (isEscaped(text, j) || isSourceEscaped?.(j)) continue;
      if (text[j + 1] === '$') break;
      close = j;
      break;
    }

    if (close > i + 1) {
      const afterClose = text[close + 1];
      const body = text.slice(i + 1, close);
      if ((!afterClose || !CLOSING_FORBIDDEN_NEXT.test(afterClose)) && isLikelySingleDollarMath(body)) {
        spans.push({ start: i, end: close + 1, value: body });
        i = close + 1;
        continue;
      }
    }
    i += 1;
  }
  return spans;
}

function isClosingFenceLine(trimmed: string, fenceChar: string, minLen: number): boolean {
  let i = 0;
  while (i < trimmed.length && trimmed[i] === fenceChar) i += 1;
  if (i < minLen) return false;
  while (i < trimmed.length && (trimmed[i] === ' ' || trimmed[i] === '\t')) i += 1;
  return i === trimmed.length || (i === trimmed.length - 1 && trimmed[i] === '\r');
}

/** Scans raw markdown while skipping fenced code blocks and inline code spans
 *  to detect whether any validated single-dollar inline math `$...$` exists. */
export function containsSingleDollarMath(text: string): boolean {
  if (!text?.includes('$')) return false;
  const lines = text.split('\n');
  let activeFenceChar = '';
  let activeFenceLen = 0;

  for (const line of lines) {
    if (activeFenceChar) {
      const trimmed = line.replace(/^[ \t]*(?:>[ \t]*)*/, '');
      if (isClosingFenceLine(trimmed, activeFenceChar, activeFenceLen)) {
        activeFenceChar = '';
        activeFenceLen = 0;
      }
      continue;
    }
    const fenceMatch = FENCE_OPEN_RE.exec(line);
    if (fenceMatch) {
      const marker = fenceMatch[1];
      activeFenceChar = marker[0];
      activeFenceLen = marker.length;
      continue;
    }
    if (!line.includes('$')) continue;
    // Strip inline code spans (`...`) on this line before scanning for `$...$`.
    let cleaned = line;
    if (line.includes('`')) {
      let out = '';
      let cursor = 0;
      while (cursor < line.length) {
        if (line[cursor] === '`') {
          let ticks = 0;
          while (cursor + ticks < line.length && line[cursor + ticks] === '`') ticks += 1;
          const delimiter = '`'.repeat(ticks);
          const end = line.indexOf(delimiter, cursor + ticks);
          if (end !== -1) {
            out += ' '.repeat(end + ticks - cursor);
            cursor = end + ticks;
            continue;
          }
        }
        out += line[cursor];
        cursor += 1;
      }
      cleaned = out;
    }
    if (findSingleDollarMathSpans(cleaned).length > 0) return true;
  }
  return false;
}

/** True when `text` can produce a math node under `remark-math` (double-dollar
 *  `$$...$$`, fenced `math` blocks, or heuristic single-dollar inline `$...$`)
 *  and `rehype-katex`. */
export function containsMarkdownMath(text: string): boolean {
  if (!text) return false;
  if (text.includes('$$')) return true;
  if (text.includes('math') && FENCED_MATH_RE.test(text)) return true;
  return containsSingleDollarMath(text);
}
