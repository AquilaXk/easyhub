import { bySlide, rectangleGap, reviewDeclaredRelations } from '../pptx-relations.mjs';
import { fontAvailable } from './fonts.mjs';
import { measureTextBlock } from './wrap.mjs';

function channelLuminance(value) {
  const srgb = value / 255;
  return srgb <= 0.03928 ? srgb / 12.92 : ((srgb + 0.055) / 1.055) ** 2.4;
}

export function relativeLuminance(hex) {
  const raw = String(hex || '')
    .replace(/^#/, '')
    .slice(-6);
  if (!/^[0-9A-Fa-f]{6}$/.test(raw)) return null;
  const red = channelLuminance(Number.parseInt(raw.slice(0, 2), 16));
  const green = channelLuminance(Number.parseInt(raw.slice(2, 4), 16));
  const blue = channelLuminance(Number.parseInt(raw.slice(4, 6), 16));
  return 0.2126 * red + 0.7152 * green + 0.0722 * blue;
}

export function contrastRatio(foreground, background) {
  const first = relativeLuminance(foreground);
  const second = relativeLuminance(background);
  if (first == null || second == null) return null;
  const light = Math.max(first, second);
  const dark = Math.min(first, second);
  return (light + 0.05) / (dark + 0.05);
}

// A short label (a chevron stage, a node name, a step number) sits by design
// next to its neighbour in the run or its own note; the block gap applies
// between blocks of copy, not inside a labelled construct.
const LABEL_MAX_CHARS = 16;

const paragraphsOf = (box) => (Array.isArray(box?.paragraphs) ? box.paragraphs : []);

function isLabelBox(box) {
  const text = paragraphsOf(box)
    .map((paragraph) => String(paragraph.text ?? '').trim())
    .filter(Boolean)
    .join('\n');
  return text.length > 0 && text.length <= LABEL_MAX_CHARS && !text.includes('\n');
}

export function reviewShapeSpacing(boxes = [], { minimumGap = 21.6 } = {}) {
  const issues = [];
  for (const [slide, shapes] of bySlide(boxes)) {
    for (let first = 0; first < shapes.length; first += 1) {
      for (let second = first + 1; second < shapes.length; second += 1) {
        const left = shapes[first];
        const right = shapes[second];
        const horizontal = Math.max(left.left - (right.left + right.width), right.left - (left.left + left.width));
        const vertical = Math.max(left.top - (right.top + right.height), right.top - (left.top + left.height));
        // Boxes clear of each other on exactly one axis are neighbours in a
        // row or a column; clear on both is a diagonal, clear on neither is an
        // overlap, and neither is a gap this rule measures.
        const apartHorizontally = horizontal >= 0;
        const apartVertically = vertical >= 0;
        if (apartHorizontally === apartVertically) continue;
        const gap = apartHorizontally ? horizontal : vertical;
        if (gap >= minimumGap) continue;
        if (isLabelBox(left) || isLabelBox(right)) continue;
        if (!apartHorizontally) {
          const aligned = Math.min(left.left + left.width, right.left + right.width) - Math.max(left.left, right.left);
          if (aligned >= Math.min(left.width, right.width) * 0.6) continue;
        }
        issues.push({
          code: 'shapes_too_close',
          path: `/slide[${slide}]/shape[${right.shape}]`,
          message: `Shapes ${left.shape} and ${right.shape} sit ${gap.toFixed(1)}pt apart; keep at least ${minimumGap}pt between blocks.`,
          gap: Number(gap.toFixed(1)),
        });
      }
    }
  }
  return issues;
}

export function reviewTextContrast(boxes = []) {
  const issues = [];
  for (const box of boxes) {
    const background = box.background;
    if (!background) continue;
    let worst = null;
    for (const paragraph of paragraphsOf(box)) {
      if (!String(paragraph.text ?? '').trim()) continue;
      const ratio = contrastRatio(paragraph.color || '000000', background);
      if (ratio == null) continue;
      const size = Math.max(1, Number(paragraph.fontSize) || 18);
      const large = size >= 18 || (size >= 14 && paragraph.bold === true);
      const minimum = large ? 3 : 4.5;
      if (ratio >= minimum) continue;
      if (!worst || ratio < worst.ratio) worst = { ratio, minimum, size };
    }
    if (!worst) continue;
    issues.push({
      code: 'low_contrast',
      path: `/slide[${box.slide}]/shape[${box.shape}]`,
      message: `Text contrast is ${worst.ratio.toFixed(2)}:1 against its background; ${worst.minimum}:1 is the readable minimum at ${Math.round(worst.size)}pt.`,
      ratio: Number(worst.ratio.toFixed(2)),
      minimum: worst.minimum,
    });
  }
  return issues;
}

const CJK_TEXT = /[\u1100-\u11FF\u3130-\u318F\uAC00-\uD7AF\u3040-\u30FF\u4E00-\u9FFF]/;
const CJK_TRACKING_RATIO = 0.05;

export function reviewCjkTracking(boxes = []) {
  const issues = [];
  for (const box of boxes) {
    let worst = null;
    for (const paragraph of paragraphsOf(box)) {
      const text = String(paragraph.text ?? '');
      if (!CJK_TEXT.test(text)) continue;
      const tracking = Number(paragraph.charSpacing) || 0;
      if (tracking <= 0) continue;
      const size = Math.max(1, Number(paragraph.fontSize) || 18);
      const ratio = tracking / size;
      if (ratio <= CJK_TRACKING_RATIO) continue;
      if (!worst || ratio > worst.ratio) worst = { ratio, tracking, size };
    }
    if (!worst) continue;
    issues.push({
      code: 'cjk_letter_spacing',
      path: `/slide[${box.slide}]/shape[${box.shape}]`,
      message: `Hangul or CJK text carries ${worst.tracking.toFixed(1)}pt of tracking at ${Math.round(worst.size)}pt (${Math.round(worst.ratio * 100)}% of the size); the syllables of a word read as separate characters.`,
      tracking: Number(worst.tracking.toFixed(1)),
    });
  }
  return issues;
}

// The largest type size a block of paragraphs sets, 0 when none states one.
function largestFontSize(paragraphs) {
  return Math.max(0, ...paragraphs.map((paragraph) => Number(paragraph.fontSize) || 0));
}

function narrowBoxIssue(box, paragraphs, measured, usableWidth, path) {
  if (box.wrap === false) return null;
  const bodySize = largestFontSize(paragraphs);
  const longestRun = Number(measured.longestRun) || measured.width;
  if (longestRun > usableWidth * 1.02) {
    return {
      code: 'text_box_too_narrow',
      path,
      message: `A word needs about ${Math.round(longestRun)}pt but the shape offers ${Math.round(usableWidth)}pt, so the text breaks mid-word.`,
    };
  }
  if (measured.lines >= 3 && bodySize > 0 && usableWidth < bodySize * 7) {
    return {
      code: 'text_box_too_narrow',
      path,
      message: `The box offers ${Math.round(usableWidth)}pt of measure for ${Math.round(bodySize)}pt text, so its ${measured.lines} lines carry one or two words each.`,
    };
  }
  return null;
}

function outOfBoundsIssue(box, slideWidth, slideHeight, path) {
  if (!(slideWidth > 0 && slideHeight > 0)) return null;
  const right = (Number(box.left) || 0) + (Number(box.width) || 0);
  const bottom = (Number(box.top) || 0) + (Number(box.height) || 0);
  if (Number(box.left) < -1 || Number(box.top) < -1 || right > slideWidth + 1 || bottom > slideHeight + 1) {
    return { code: 'shape_out_of_bounds', path, message: 'Shape extends past the slide edge.' };
  }
  return null;
}

function usableTextArea(box) {
  const inset = (name) => Number(box[name]) || 0;
  return {
    usableWidth: Math.max(1, (Number(box.width) || 0) - inset('insetLeft') - inset('insetRight')),
    usableHeight: Math.max(1, (Number(box.height) || 0) - inset('insetTop') - inset('insetBottom')),
  };
}

function unavailableFonts(paragraphs, isFontAvailable) {
  return [
    ...new Set(
      paragraphs
        .map((paragraph) => String(paragraph.fontName || '').trim())
        .filter((name) => name && !isFontAvailable(name))
    ),
  ];
}

function overflowIssue(measured, usableHeight, { tolerance, substituted, path }) {
  const allowance = substituted ? tolerance * 1.12 : tolerance;
  if (!(measured.height > usableHeight * allowance)) return null;
  return {
    code: 'text_overflow',
    path,
    message:
      `Text needs about ${Math.round(measured.height)}pt but the shape allows ${Math.round(usableHeight)}pt.` +
      (substituted ? ' The font is not installed here, so the measurement is approximate.' : ''),
    overflow: Math.round(measured.height - usableHeight),
    lines: measured.lines,
    ...(substituted ? { approximate: true } : {}),
  };
}

function textBoxFitIssues(box, { slideWidth, slideHeight, tolerance, isFontAvailable }) {
  const paragraphs = paragraphsOf(box);
  const path = `/slide[${box.slide}]/shape[${box.shape}]`;
  const { usableWidth, usableHeight } = usableTextArea(box);
  const measured = measureTextBlock(paragraphs, { width: box.wrap === false ? 0 : usableWidth });
  const fonts = unavailableFonts(paragraphs, isFontAvailable);
  const clipped =
    box.wrap === false && measured.width > usableWidth * tolerance
      ? {
          code: 'text_clipped',
          path,
          message: `Unwrapped text is about ${Math.round(measured.width)}pt wide inside a ${Math.round(usableWidth)}pt shape.`,
        }
      : null;
  return [
    ...fonts.map((font) => ({
      code: 'font_unavailable',
      path,
      message: `Font "${font}" is not installed, so PowerPoint may substitute it and change the layout.`,
      font,
    })),
    overflowIssue(measured, usableHeight, { tolerance, substituted: fonts.length > 0, path }),
    clipped,
    narrowBoxIssue(box, paragraphs, measured, usableWidth, path),
    outOfBoundsIssue(box, slideWidth, slideHeight, path),
  ].filter(Boolean);
}

export function reviewTextBoxFit(
  boxes = [],
  { slideWidth = 0, slideHeight = 0, tolerance = 1.04, isFontAvailable = fontAvailable } = {}
) {
  const issues = [];
  for (const box of boxes) {
    const paragraphs = paragraphsOf(box);
    if (!paragraphs.some((paragraph) => String(paragraph.text ?? '').trim())) continue;
    if (box.autofit === true) continue;
    issues.push(...textBoxFitIssues(box, { slideWidth, slideHeight, tolerance, isFontAvailable }));
  }
  return issues;
}

// A statement slide (one thesis, quote, or number and air) is balanced by its
// air, not by filling the canvas; the same criterion design-review uses for
// authored decks, read here from the text boxes.
function statementSlides(boxes = []) {
  const perSlide = new Map();
  for (const box of boxes) {
    const paragraphs = paragraphsOf(box);
    const text = paragraphs
      .map((paragraph) => String(paragraph.text || ''))
      .join('')
      .trim();
    if (!text) continue;
    const entry = perSlide.get(box.slide) || { count: 0, sizes: [], chars: 0 };
    entry.count += 1;
    entry.sizes.push(largestFontSize(paragraphs));
    entry.chars += text.length;
    perSlide.set(box.slide, entry);
  }
  const result = new Set();
  for (const [slide, entry] of perSlide) {
    if (entry.count > 5) continue;
    const largest = Math.max(...entry.sizes);
    if (largest >= 42 || entry.sizes.filter((size) => size >= 34).length >= 2 || (largest >= 24 && entry.chars <= 280))
      result.add(slide);
  }
  return result;
}

// A band this deep with content above and below it reads as an unfinished
// page, not as air: the eye crosses it looking for the missing region.
const HOLLOW_BAND = 108; // 1.5in at 72pt per inch

const CARRIER_KINDS = new Set(['p:graphicFrame', 'p:pic', 'p:grpSp']);
// The writer names a drawn vector `easyhub-svg:<svg>` and a drawn raster `easyhub-device:<kind>`; the normalizer renames the vector "Icon" once its SVG is attached.
const DEVICE_NAME = /^(?:easyhub-svg:|easyhub-device:|Icon$)/;

function carriesObject(content = []) {
  return content.some((shape) => CARRIER_KINDS.has(shape.kind) && !DEVICE_NAME.test(String(shape.name || '')));
}

// The deepest empty band between the slide's content, measured on merged
// intervals so overlapping shapes (a value over its field) never open a gap.
function hollowBand(content = []) {
  const intervals = content
    .map((shape) => [shape.top, shape.top + Math.max(0, shape.height)])
    .sort((left, right) => left[0] - right[0]);
  let reach = intervals.length ? intervals[0][1] : 0;
  let depth = 0;
  let top = 0;
  for (const [start, end] of intervals.slice(1)) {
    if (start - reach > depth) {
      depth = start - reach;
      top = reach;
    }
    reach = Math.max(reach, end);
  }
  return { depth, top };
}

function titleLineHollow(slideBoxes, content, slideHeight) {
  const texts = slideBoxes
    .map((box) => ({ box, size: largestFontSize(paragraphsOf(box)) }))
    .filter(({ box }) => (box.paragraphs || []).some((paragraph) => String(paragraph.text || '').trim()));
  if (texts.length < 2) return null;
  const title = texts.reduce((largest, entry) => (entry.size > largest.size ? entry : largest));
  if (title.size < 24 || title.size >= 34 || !(Number(title.box.top) < slideHeight * 0.25)) return null;
  const hollow = hollowBand(content);
  if (hollow.depth <= HOLLOW_BAND || hollow.top < Number(title.box.top) + Number(title.box.height) - 1) return null;
  const below = hollow.top + hollow.depth - 1;
  if (!texts.some((entry) => entry !== title && entry.size >= 14 && Number(entry.box.top) >= below)) return null;
  return hollow;
}

function statementSlideIssue(slide, slideBoxes, content, slideHeight) {
  const hollow = titleLineHollow(slideBoxes, content, slideHeight);
  if (!hollow) return null;
  return {
    severity: 'info',
    code: 'title_line_hollow',
    path: `/slide[${slide}]`,
    message: `Only a title and a line under it, with an empty band ${Math.round(hollow.depth)}pt deep between them. A statement page sets its claim large in the air; a content page brings its evidence into the band, or moves the line up under the title.`,
    hollowBand: Math.round(hollow.depth),
    hollowTop: Math.round(hollow.top),
  };
}

function edgeBalanceIssue(slide, content, slideHeight) {
  const top = Math.min(...content.map((shape) => shape.top));
  const bottom = Math.max(...content.map((shape) => shape.top + shape.height));
  const topEmpty = Math.max(0, top);
  const bottomEmpty = Math.max(0, slideHeight - bottom);
  const heavyBottom = bottomEmpty > slideHeight * 0.3 && bottomEmpty - topEmpty > slideHeight * 0.24;
  const heavyTop = topEmpty > slideHeight * 0.3 && topEmpty - bottomEmpty > slideHeight * 0.24;
  if (!heavyBottom && !heavyTop) {
    const hollow = hollowBand(content);
    if (hollow.depth <= HOLLOW_BAND) return null;
    return {
      code: 'vertical_imbalance',
      path: `/slide[${slide}]`,
      message: `An empty band ${Math.round(hollow.depth)}pt deep (${(hollow.depth / 72).toFixed(2)}in) runs from ${Math.round(hollow.top)}pt to ${Math.round(hollow.top + hollow.depth)}pt with content above and below it; extend a region into the band or move the lower block up.`,
      hollowBand: Math.round(hollow.depth),
      hollowTop: Math.round(hollow.top),
    };
  }
  return {
    code: 'vertical_imbalance',
    path: `/slide[${slide}]`,
    message: heavyBottom
      ? `Content ends ${Math.round(bottomEmpty)}pt above the slide bottom while starting ${Math.round(topEmpty)}pt from the top; rebalance the layout or extend content regions downward.`
      : `Content starts ${Math.round(topEmpty)}pt from the slide top while ending ${Math.round(bottomEmpty)}pt above the bottom; rebalance the layout upward.`,
    emptyTop: Math.round(topEmpty),
    emptyBottom: Math.round(bottomEmpty),
  };
}

export function reviewVerticalBalance(bounds = [], { slideWidth = 0, slideHeight = 0, boxes = [] } = {}) {
  if (!(slideHeight > 0) || !(slideWidth > 0)) return [];
  const issues = [];
  const statements = statementSlides(boxes);
  for (const [slide, shapes] of bySlide(bounds)) {
    const content = shapes.filter(
      (shape) => Math.max(0, shape.width) * Math.max(0, shape.height) < slideWidth * slideHeight * 0.8
    );
    if (!content.length) continue;
    const issue =
      statements.has(slide) && !carriesObject(content)
        ? statementSlideIssue(
            slide,
            boxes.filter((box) => box.slide === slide),
            content,
            slideHeight
          )
        : edgeBalanceIssue(slide, content, slideHeight);
    if (issue) issues.push(issue);
  }
  return issues;
}

export function reviewStatLabelProximity(boxes = [], { maximumGap = 36 } = {}) {
  const issues = [];
  for (const [slide, shapes] of bySlide(boxes)) {
    issues.push(...reviewDeclaredRelations(shapes, maximumGap));
    for (const box of shapes) {
      if (box.relation?.role === 'value') continue;
      const paragraphs = paragraphsOf(box);
      const text = paragraphs
        .map((paragraph) => String(paragraph.text ?? ''))
        .join(' ')
        .trim();
      const size = largestFontSize(paragraphs);
      if (size < 28 || !text || text.length > 16 || !/\d/.test(text)) continue;
      const letters = (text.match(/\p{L}/gu) || []).length;
      if (letters > text.replace(/\s/g, '').length * 0.5) continue;
      const nearest = shapes
        .filter((candidate) => candidate !== box)
        .filter((candidate) => largestFontSize(paragraphsOf(candidate)) <= 20)
        .filter((candidate) => candidate.paragraphs?.some((paragraph) => String(paragraph.text || '').trim()))
        .sort((first, second) => rectangleGap(box, first) - rectangleGap(box, second))[0];
      if (!nearest) continue;
      const gap = rectangleGap(box, nearest);
      if (gap <= maximumGap) continue;
      issues.push({
        code: 'stat_label_detached',
        severity: 'info',
        confidence: 'inferred',
        path: `/slide[${slide}]/shape[${box.shape}]`,
        message: `The stat "${text}" is ${Math.round(gap)}pt from the nearest small text. Its label is unknown; inspect the relationship before moving either element.`,
        gap: Math.round(gap),
      });
    }
  }
  return issues;
}
