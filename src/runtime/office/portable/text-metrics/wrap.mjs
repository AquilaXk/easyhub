import { CJK, measureTextWidth } from './fonts.mjs';

// PowerPoint's single line spacing is 1.2 em for every face — probe 2026-09-04
// read BoundHeight / lines / size = 1.200 for Noto Sans KR, Noto Serif KR,
// Malgun Gothic, Noto Sans, Arial, and Calibri at 18 and 36 pt. The canvas's
// font bounding box (1.33 for Malgun, 1.44 for Noto Serif KR) is the face's own
// metric, not the pitch PowerPoint lays out, so it is not used. A percentage
// line spacing multiplies the 1.2.
const LINE_HEIGHT_RATIO = 1.2;
// Line-break prohibitions (kinsoku): a closing mark never starts a line, an opening mark never ends one.
const NO_LINE_START = /^[,.、。，．:;!?%)\]}」』〉》】〕’”…·]$/;
const NO_LINE_END = /^[([{「『〈《【〔‘“]$/;

// Bind a closing mark to the segment before it and an opening mark to the segment after it, so a
// break never leaves "." or "," at the head of a line, the way PowerPoint wraps Korean.
function kinsoku(parts) {
  const bound = [];
  for (const part of parts) {
    const last = bound[bound.length - 1];
    if (last !== undefined && last !== ' ' && (NO_LINE_START.test(part) || NO_LINE_END.test(last))) {
      bound[bound.length - 1] = last + part;
      continue;
    }
    bound.push(part);
  }
  return bound;
}

function segments(text) {
  const parts = [];
  let buffer = '';
  for (const character of String(text ?? '')) {
    if (character === ' ') {
      if (buffer) parts.push(buffer);
      parts.push(' ');
      buffer = '';
      continue;
    }
    if (CJK.test(character)) {
      if (buffer) parts.push(buffer);
      parts.push(character);
      buffer = '';
      continue;
    }
    buffer += character;
  }
  if (buffer) parts.push(buffer);
  return kinsoku(parts);
}

// The longest prefix of a run that still fits the measure, never empty: a run
// with no break opportunity has to give up characters or the line never ends.
function headThatFits(text, limit, font) {
  const characters = [...text];
  if (characters.length <= 1) return characters[0] ?? '';
  let low = 1;
  let high = characters.length;
  while (low < high) {
    const mid = (low + high + 1) >>> 1;
    if (measureTextWidth(characters.slice(0, mid).join(''), font) <= limit) {
      low = mid;
    } else {
      high = mid - 1;
    }
  }
  return characters.slice(0, low).join('');
}

export function wrapParagraph(text, width, font = {}) {
  const value = String(text ?? '');
  if (!value) return [''];
  const limit = Math.max(1, Number(width) || 1);
  const lines = [];
  let current = '';
  for (const part of segments(value)) {
    const candidate = `${current}${part}`;
    if (current && measureTextWidth(candidate.trimEnd(), font) > limit) {
      lines.push(current.trimEnd());
      current = part === ' ' ? '' : part;
    } else {
      current = candidate;
    }
    // A run with no break opportunity — a figure like 47,210, a long URL, a
    // compound Latin word — still does not fit: PowerPoint breaks it between
    // characters rather than letting it hang out of the box, so a measurement
    // that keeps it on one line reports a height the render never uses and the
    // overflow stays invisible.
    while (current && measureTextWidth(current, font) > limit) {
      const head = headThatFits(current, limit, font);
      if (head.length >= current.length) break;
      lines.push(head);
      current = current.slice(head.length);
    }
  }
  lines.push(current.trimEnd());
  return lines.length ? lines : [''];
}

// A paragraph whose text carries soft breaks ('\n') is laid out as one line group per break, each at the
// size of its own runs: "GPT-5.6 Sol" at 14 pt over "Codex CLI 대비" at 10 pt is two lines, not one
// unbroken word wrapped three times. Space before and after stay with the paragraph's first and last line.
function softBreakLines(paragraph) {
  const text = String(paragraph.text ?? '');
  if (!text.includes('\n')) return [paragraph];
  const runs = Array.isArray(paragraph.runs) ? paragraph.runs : [{ text, fontSize: paragraph.fontSize }];
  const lines = [[]];
  for (const run of runs) {
    String(run.text ?? '')
      .split('\n')
      .forEach((part, index) => {
        if (index > 0) lines.push([]);
        if (part) lines[lines.length - 1].push({ ...run, text: part });
      });
  }
  const { runs: _runs, spaceBefore, spaceAfter, ...rest } = paragraph;
  return lines.map((lineRuns, index) => {
    const sizes = lineRuns.map((run) => Number(run.fontSize) || 0).filter(Boolean);
    return {
      ...rest,
      text: lineRuns.map((run) => run.text).join(''),
      fontSize: sizes.length ? Math.max(...sizes) : paragraph.fontSize,
      ...(new Set(sizes).size > 1 ? { runs: lineRuns } : {}),
      ...(index === 0 && spaceBefore ? { spaceBefore } : {}),
      ...(index === lines.length - 1 && spaceAfter ? { spaceAfter } : {}),
    };
  });
}

// lineSpacing: the PowerPoint multiple (1.0 = single); a paragraph's own
// `lineSpacing` (read from lnSpc) overrides it. `lineHeightRatio` is the legacy
// pitch-per-em override for callers that already resolved spacing themselves.
export function measureTextBlock(paragraphs = [], { width = 0, lineSpacing = 1, lineHeightRatio = 0 } = {}) {
  let height = 0;
  let lines = 0;
  let widest = 0;
  // The widest run that cannot be broken at a space or a syllable: once the
  // wrap breaks such a run between characters, the laid-out width no longer
  // shows that the measure is narrower than the text it has to carry.
  let longestRun = 0;
  for (const paragraph of paragraphs.flatMap(softBreakLines)) {
    const font = {
      fontName: paragraph.fontName,
      fontSize: paragraph.fontSize,
      bold: paragraph.bold,
      italic: paragraph.italic,
    };
    const size = Math.max(1, Number(paragraph.fontSize) || 18);
    const multiple =
      Number(paragraph.lineSpacing) > 0 ? Number(paragraph.lineSpacing) : Math.max(0.5, Number(lineSpacing) || 1);
    const pitch = lineHeightRatio > 0 ? lineHeightRatio : LINE_HEIGHT_RATIO * multiple;
    // Runs of different sizes ("+4.3" at 47 pt, "%p" at 19 pt) are measured each at its own size: read at the first
    // run's size, a figure with its small unit was reported as breaking mid-word and overflowing its box. When the
    // whole paragraph fits one line that way, it is one line.
    const runs =
      Array.isArray(paragraph.runs) && new Set(paragraph.runs.map((run) => run.fontSize)).size > 1
        ? paragraph.runs
        : null;
    if (runs) {
      const total = runs.reduce((sum, run) => sum + measureTextWidth(run.text, { ...font, fontSize: run.fontSize }), 0);
      if (!(width > 0) || total <= width) {
        widest = Math.max(widest, total);
        longestRun = Math.max(longestRun, total);
        lines += 1;
        height += size * pitch;
        height += Math.max(0, Number(paragraph.spaceBefore) || 0) + Math.max(0, Number(paragraph.spaceAfter) || 0);
        continue;
      }
    }
    const wrapped = width > 0 ? wrapParagraph(paragraph.text, width, font) : [String(paragraph.text ?? '')];
    for (const line of wrapped) widest = Math.max(widest, measureTextWidth(line, font));
    for (const part of segments(paragraph.text)) {
      if (part !== ' ') longestRun = Math.max(longestRun, measureTextWidth(part, font));
    }
    lines += wrapped.length;
    height += wrapped.length * size * pitch;
    height += Math.max(0, Number(paragraph.spaceBefore) || 0);
    height += Math.max(0, Number(paragraph.spaceAfter) || 0);
  }
  return { height, lines, width: widest, longestRun };
}

// The sizes a shrinking box may land on. A percentage search lands on 14.88 pt
// beside 24 pt copy, which reads as a mistake on the page; the repair keeps the
// text on a type ladder, the same rule the authoring kit follows.
const TYPE_LADDER = Object.freeze([
  96, 80, 72, 66, 60, 54, 48, 44, 40, 36, 32, 28, 26, 24, 22, 20, 18, 16, 15, 14, 13, 12, 11, 10, 9, 8,
]);

export function shrinkFontSizeToFit(
  paragraphs = [],
  { width = 0, height = 0, minimumFontSize = 8, steps = null } = {}
) {
  const sizes = paragraphs.map((paragraph) => Math.max(1, Number(paragraph.fontSize) || 18));
  const largest = Math.max(...sizes, 1);
  const floor = Math.max(1, Number(minimumFontSize) || 8);
  // The caller's floor is the last resort under the ladder: a box that fits
  // nothing larger still has to be answered, and refusing the repair would
  // leave the overflow it was called to fix.
  const ladder = [...new Set([largest, ...(Array.isArray(steps) && steps.length ? steps : TYPE_LADDER), floor])]
    .map(Number)
    .filter((size) => Number.isFinite(size) && size <= largest && size >= floor)
    .sort((left, right) => right - left);
  for (const candidate of ladder) {
    const factor = candidate / largest;
    const scaled = paragraphs.map((paragraph, index) => ({
      ...paragraph,
      // A box of mixed sizes keeps its proportions; a half point is the finest
      // step PowerPoint stores, so the secondary runs stay on real sizes too.
      fontSize: Math.max(floor, Math.round(sizes[index] * factor * 2) / 2),
    }));
    const measured = measureTextBlock(scaled, { width });
    if (measured.height <= height) {
      return { scale: factor, sizes: scaled.map((paragraph) => paragraph.fontSize) };
    }
  }
  return { scale: 0, sizes: [] };
}
