/**
 * Single-pass O(N) ECMA-48 / VT escape sequence stripper (CSI, OSC, DCS/SOS/PM/APC,
 * nF, Fe/Fp/Fs, and 8-bit C1 equivalents). Avoids regex backtracking on untrusted tool output.
 */
export function stripAnsiEscapes(input) {
  const str = String(input ?? '');
  const len = str.length;
  let out = '';
  let chunkStart = 0;
  let i = 0;
  let c1OscSkipUntil = 0;
  let c1StrSkipUntil = 0;

  while (i < len) {
    const code = str.charCodeAt(i);
    let end = -1;

    if (code === 0x1b) {
      if (i + 1 < len) {
        const next = str.charCodeAt(i + 1);
        if (next === 0x5b) {
          // 7-bit CSI: ESC [ params(0x30..0x3f)* intermediates(0x20..0x2f)* final(0x40..0x7e)
          end = scanCsi(str, i + 2, len);
        } else if (next === 0x5d) {
          // 7-bit OSC: ESC ] payload (BEL | ESC \ | 0x9c)
          end = scanStringSequence(str, i + 2, len, true, true);
        } else if (next === 0x50 || next === 0x58 || next === 0x5e || next === 0x5f) {
          // DCS (P), SOS (X), PM (^), APC (_): ESC <intro> payload (ESC \ | 0x9c)
          end = scanStringSequence(str, i + 2, len, false, true);
        } else if (next >= 0x20 && next <= 0x2f) {
          // nF sequence: ESC intermediate(0x20..0x2f)+ final(0x30..0x7e)
          let j = i + 2;
          while (j < len) {
            const c = str.charCodeAt(j);
            if (c >= 0x20 && c <= 0x2f) {
              j += 1;
            } else {
              break;
            }
          }
          if (j < len && str.charCodeAt(j) >= 0x30 && str.charCodeAt(j) <= 0x7e) {
            end = j + 1;
          }
        } else if (next >= 0x30 && next <= 0x7e) {
          // 2-byte Fe / Fp / Fs sequence (e.g. ESC c, ESC 7, ESC 8, ESC M)
          end = i + 2;
        }
      }
    } else if (code === 0x9b) {
      // 8-bit C1 CSI
      end = scanCsi(str, i + 1, len);
    } else if (code === 0x9d) {
      // 8-bit C1 OSC (require explicit terminator so stray U+009D does not erase trailing text)
      if (i >= c1OscSkipUntil) {
        const res = scanStringSequence(str, i + 1, len, true, false);
        if (res >= 0) end = res;
        else c1OscSkipUntil = -res - 1;
      }
    } else if (code === 0x90 || code === 0x98 || code === 0x9e || code === 0x9f) {
      // 8-bit C1 DCS / SOS / PM / APC (require explicit terminator)
      if (i >= c1StrSkipUntil) {
        const res = scanStringSequence(str, i + 1, len, false, false);
        if (res >= 0) end = res;
        else c1StrSkipUntil = -res - 1;
      }
    }

    if (end >= 0) {
      if (i > chunkStart) out += str.slice(chunkStart, i);
      i = end;
      chunkStart = end;
    } else {
      i += 1;
    }
  }

  if (chunkStart === 0) return str;
  if (chunkStart < len) out += str.slice(chunkStart);
  return out;
}

function scanCsi(str, start, len) {
  let j = start;
  while (j < len) {
    const c = str.charCodeAt(j);
    if (c >= 0x30 && c <= 0x3f) {
      j += 1;
    } else {
      break;
    }
  }
  while (j < len) {
    const c = str.charCodeAt(j);
    if (c >= 0x20 && c <= 0x2f) {
      j += 1;
    } else {
      break;
    }
  }
  if (j < len) {
    const c = str.charCodeAt(j);
    if (c >= 0x40 && c <= 0x7e) return j + 1;
  }
  return -1;
}

/**
 * Scans an OSC / DCS / SOS / PM / APC payload.
 * Returns a non-negative end offset on match, or `-(abortIndex + 1)` when an
 * unterminated 8-bit C1 sequence aborts so callers can skip redundant rescans in O(N).
 */
function scanStringSequence(str, start, len, allowBel, consumeUnterminated) {
  let j = start;
  while (j < len) {
    const c = str.charCodeAt(j);
    if (allowBel && c === 0x07) return j + 1;
    if (c === 0x9c) return j + 1;
    if (c === 0x18 || c === 0x1a) {
      // ECMA-48 CAN / SUB cancels an active control string.
      return consumeUnterminated ? j + 1 : -(j + 1);
    }
    if (c === 0x1b) {
      if (j + 1 < len && str.charCodeAt(j + 1) === 0x5c) return j + 2;
      // Non-ST ESC aborts an unterminated 7-bit string sequence at `j` so the next ESC sequence parses cleanly.
      return consumeUnterminated ? j : -(j + 1);
    }
    j += 1;
  }
  return consumeUnterminated ? len : -(len + 1);
}

export const MIN_RESULT_LINE_CHARS = 24;
export const RESULT_LINE_HARD_MAX = 80;
// Hard cap for the parenthesized header arg summary so a long path/query does
// not eat the whole header line; anything longer is truncated with an ellipsis.
export const SUMMARY_MAX_CHARS = 48;
export const HEADER_FAILURE_STATUS_MAX = 32;

// Collapsed tool headers/details are laid out as single rows. Never let raw
// C0/control bytes (CR, tabs, cursor escapes, etc.) reach those rows.
// biome-ignore lint/suspicious/noControlCharactersInRegex: control characters are what is replaced.
const INLINE_CONTROL_RE = /[\u0000-\u001F\u007F]/g;

export function safeInlineText(value) {
  return stripAnsiEscapes(String(value ?? ''))
    .replace(/\r\n?/g, '\n')
    .replace(/\t/g, ' ')
    .replace(/\n+/g, ' ')
    .replace(INLINE_CONTROL_RE, ' ')
    .replace(/\s+/g, ' ')
    .trim();
}

export function clipPlain(text, maxChars) {
  const value = safeInlineText(text);
  const max = Math.max(1, Number(maxChars) || 1);
  if (value.length <= max) return value;
  return `${value.slice(0, Math.max(0, max - 1))}…`;
}

function normalizeCount(value) {
  const n = Number(value || 0);
  return Number.isFinite(n) ? Math.max(0, Math.floor(n)) : 0;
}

export function normalizeCountMap(value = {}) {
  const out = {};
  for (const [key, raw] of Object.entries(value || {})) {
    if (raw && typeof raw === 'object') {
      out[key] = { ...raw, count: normalizeCount(raw.count) };
    } else {
      out[key] = normalizeCount(raw);
    }
  }
  return out;
}

// `+N`/`-N` line-delta tokens inside a detail row ("+177 lines"). Surfaces
// color the token (TUI theme / desktop CSS); the SPLIT lives here so both
// recognize the same grammar.
const LINE_DELTA_RE = /(^|[\s([,{·])([+-]\s*\d+)(?=\s+Lines?\b)/gi;

export function splitLineDeltaTokens(text) {
  const value = String(text ?? '');
  const parts = [];
  let last = 0;
  for (const match of value.matchAll(LINE_DELTA_RE)) {
    const prefix = match[1] || '';
    const token = (match[2] || '').replace(/\s+/g, '');
    const tokenStart = match.index + prefix.length;
    if (match.index > last) parts.push({ text: value.slice(last, match.index) });
    if (prefix) parts.push({ text: prefix });
    if (token) parts.push({ text: token, delta: token.startsWith('+') ? '+' : '-' });
    last = tokenStart + (match[2] || '').length;
  }
  if (last < value.length) parts.push({ text: value.slice(last) });
  return parts;
}
