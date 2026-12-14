import { createCanvas, GlobalFonts } from '@napi-rs/canvas';
import { warmupInstalledOfficeFonts } from '../font-provisioner.mjs';

export const CJK = /[\u1100-\u115F\u2E80-\uA4CF\uAC00-\uD7A3\uF900-\uFAFF\uFE30-\uFE6F\uFF00-\uFF60\uFFE0-\uFFE6]/;
// Families that carry their own Hangul / CJK glyphs. Any other face (Arial, Calibri, Noto Sans) hands
// CJK runs to PowerPoint's East Asian theme font, so those runs are measured in that fallback rather
// than in the canvas's own (half-width) substitute. Probe 2026-09-04: Arial 18 pt wrapped the same
// Korean sentence to 3 lines in PowerPoint and 2 lines in the canvas before this.
const CJK_FAMILY =
  /noto (sans|serif) (kr|sc|tc|jp|cjk)|malgun|batang|gulim|dotum|yahei|jhenghei|yu gothic|meiryo|ms (gothic|mincho)|simsun|simhei|pingfang|hiragino|apple sd|nanum/i;

let measureContext = null;

function context() {
  if (!measureContext) measureContext = createCanvas(8, 8).getContext('2d');
  return measureContext;
}

// Office stores the localized or weight-suffixed name (맑은 고딕, Malgun Gothic
// Semilight, Calibri Light); the canvas only resolves the registered family, and
// an unresolved name silently measures in a fallback face at roughly half the
// Hangul width. Map to the registered family plus a numeric weight instead.
const FONT_ALIASES = Object.freeze({
  '맑은 고딕': 'Malgun Gothic',
  바탕: 'Batang',
  돋움: 'Dotum',
  굴림: 'Gulim',
  본고딕: 'Noto Sans KR',
  본명조: 'Noto Serif KR',
  微软雅黑: 'Microsoft YaHei',
  微軟正黑體: 'Microsoft JhengHei',
  游ゴシック: 'Yu Gothic',
  メイリオ: 'Meiryo',
});
const WEIGHT_SUFFIX = /\s+(semilight|light|semibold|medium|black|thin|extrabold)$/iu;
// Semilight faces register at weight 300 (Windows enumerates Malgun Gothic
// Semilight there); a non-standard 350 makes the canvas synthesize nonsense.
const SUFFIX_WEIGHT = Object.freeze({
  thin: 100,
  light: 300,
  semilight: 300,
  medium: 500,
  semibold: 600,
  extrabold: 800,
  black: 900,
});

const RESOLVED_FONT_CACHE = new Map();
// WHY: Documents reference a bounded set of font family names; capping at 256 prevents unbounded growth across sessions.
const MAX_RESOLVED_FONT_CACHE = 256;

let installedFonts = null;
// Lower-cased family → the name the canvas registered, so a substitute is requested as enumerated.
let installedFamilyNames = null;

function installedFamilies() {
  if (!installedFonts) {
    try {
      warmupInstalledOfficeFonts();
      installedFamilyNames = new Map(
        (GlobalFonts.families || [])
          .map((entry) => String(entry?.family || '').trim())
          .filter(Boolean)
          .map((family) => [family.toLowerCase(), family])
      );
    } catch {
      installedFamilyNames = new Map();
    }
    installedFonts = new Set(installedFamilyNames.keys());
  }
  return installedFonts;
}

// Open faces with the same advance widths as the proprietary family they stand in for
// (fontconfig substitutes them the same way): a machine without Arial still measures the
// deck as PowerPoint lays it out where Arial is installed.
const METRIC_EQUIVALENTS = Object.freeze({
  arial: ['liberation sans', 'arimo'],
  helvetica: ['liberation sans', 'arimo'],
  'times new roman': ['liberation serif', 'tinos'],
  'courier new': ['liberation mono', 'cousine'],
  calibri: ['carlito'],
  cambria: ['caladea'],
  georgia: ['gelasio'],
});

/** Registered name of an installed metric-compatible substitute for a family that is not installed, else ''. */
function installedEquivalent(family) {
  const installed = installedFamilies();
  if (!installed.size || installed.has(family)) return '';
  const match = (METRIC_EQUIVALENTS[family] || []).find((candidate) => installed.has(candidate));
  return match ? installedFamilyNames.get(match) : '';
}

function resolveFont(fontName) {
  const key = String(fontName || 'Calibri');
  const cached = RESOLVED_FONT_CACHE.get(key);
  if (cached) return cached;
  let family = key.replace(/"/g, '').trim();
  family = FONT_ALIASES[family] || family;
  let weight = 0;
  const suffix = WEIGHT_SUFFIX.exec(family);
  if (suffix && !installedFamilies().has(family.toLowerCase())) {
    weight = SUFFIX_WEIGHT[suffix[1].toLowerCase()] || 0;
    family = family.replace(WEIGHT_SUFFIX, '');
  }
  const resolved = { family: installedEquivalent(family.toLowerCase()) || family, weight };
  if (RESOLVED_FONT_CACHE.size >= MAX_RESOLVED_FONT_CACHE) RESOLVED_FONT_CACHE.clear();
  RESOLVED_FONT_CACHE.set(key, resolved);
  return resolved;
}

function fontSpec(
  { fontName = 'Calibri', fontSize = 18, bold = false, italic = false } = {},
  resolved = resolveFont(fontName)
) {
  const size = Math.max(1, Number(fontSize) || 18);
  const { family, weight } = resolved;
  let weightSpec = '';
  if (bold) weightSpec = '700 ';
  else if (weight) weightSpec = `${weight} `;
  return `${italic ? 'italic ' : ''}${weightSpec}${size}px "${family}"`;
}

export function fontAvailable(name) {
  const family = (FONT_ALIASES[String(name || '').trim()] || String(name || '')).trim().toLowerCase();
  if (!family) return true;
  installedFamilies();
  if (!installedFonts.size) return true;
  if (installedFonts.has(family) || installedEquivalent(family)) return true;
  // Weight-suffixed families (Malgun Gothic Semilight, Segoe UI Semibold)
  // often enumerate only under their base family; measure with that base
  // instead of reporting the whole font missing.
  const base = family.replace(WEIGHT_SUFFIX, '');
  return base !== family && (installedFonts.has(base) || Boolean(installedEquivalent(base)));
}

// PowerPoint's East Asian fallback for a Latin face: Malgun Gothic where Windows provides it, else
// the provisioned Noto Sans KR. Resolved once, from the families the canvas actually registered.
let cjkFallback = null;
function cjkFallbackFamily() {
  if (cjkFallback) return cjkFallback;
  const families = installedFamilies();
  cjkFallback = 'Malgun Gothic';
  if (!families.has('malgun gothic') && families.has('noto sans kr')) cjkFallback = 'Noto Sans KR';
  return cjkFallback;
}

// Measured against PowerPoint's own BoundWidth (probe 2026-09-04, 45 conditions: 3 faces × 13/18/36 pt
// × Hangul / mixed / Latin / punctuation / digits): the canvas reads each face narrower than PowerPoint
// lays it out, and by a different amount for CJK glyphs than for the face's Latin and digits — Noto Sans
// KR's Latin runs 6-7 % narrow while its Hangul runs 1 %; Noto Serif KR's Hangul is exact; Malgun
// Gothic is 3-4 % narrow throughout. One factor per face wrapped a pure-Hangul line a character early
// and a digit-heavy line a character late, so the factor is per script class. Arial and Calibri measure
// within 0.5 % and carry none.
const WIDTH_CALIBRATION = Object.freeze({
  'noto sans kr': { cjk: 1.027, latin: 1.082 },
  'noto serif kr': { cjk: 1.028, latin: 1.042 },
  'malgun gothic': { cjk: 1.039, latin: 1.032 },
});

// Maximal runs of one script class, in order: the calibration below reads a
// face's CJK glyphs apart from its Latin ones, and a Latin face hands only its
// CJK runs to the fallback family.
function scriptRuns(text) {
  const runs = [];
  for (const character of text) {
    const cjk = CJK.test(character);
    const last = runs.at(-1);
    if (last && last.cjk === cjk) last.text += character;
    else runs.push({ text: character, cjk });
  }
  return runs;
}

function rawWidth(text, font, resolved = resolveFont(font.fontName)) {
  const ctx = context();
  ctx.font = fontSpec(font, resolved);
  const calibration = WIDTH_CALIBRATION[String(resolved.family).toLowerCase()];
  if (!calibration) return ctx.measureText(text).width;
  return scriptRuns(text).reduce(
    (width, run) => width + ctx.measureText(run.text).width * (run.cjk ? calibration.cjk : calibration.latin),
    0
  );
}

export function measureTextWidth(text, font = {}) {
  const value = String(text ?? '');
  if (!value) return 0;
  const resolved = resolveFont(font.fontName);
  if (!CJK.test(value) || CJK_FAMILY.test(resolved.family)) return rawWidth(value, font, resolved);
  // Mixed script in a Latin face: CJK runs go to the fallback family, the rest stays in the face.
  const cjkFont = { ...font, fontName: cjkFallbackFamily() };
  const cjkResolved = resolveFont(cjkFont.fontName);
  return scriptRuns(value).reduce(
    (width, run) => width + (run.cjk ? rawWidth(run.text, cjkFont, cjkResolved) : rawWidth(run.text, font, resolved)),
    0
  );
}
