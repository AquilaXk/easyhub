// Writes src/shared/easyhub-ribbon.ts from design/brand/easyhub-ribbon.svg.
// `--check` writes nothing and exits 1 when the committed data differs from the master.
import { readFileSync, writeFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { parsePath, parseSvg } from './brand-svg.mjs';

const target = new URL('../src/shared/easyhub-ribbon.ts', import.meta.url);

// Short in-app gradient ids for the gradients the ribbon paths reference. The
// master also defines tile-only gradients (background and rim); those are not
// part of the ribbon mark.
const GRADIENT_IDS = {
  'main-grad': 'main',
  'mid-grad': 'mid',
  'left-fold-top': 'left-top',
  'left-fold-bot': 'left-bottom',
  'right-fold-top': 'right-top',
  'right-fold-bot': 'right-bottom',
  'edge-hi': 'edge',
};

const quote = (value) => `'${String(value).replaceAll('\\', '\\\\').replaceAll("'", "\\'")}'`;

function hexColor(color) {
  return `#${color
    .map((channel) => channel.toString(16).padStart(2, '0'))
    .join('')
    .toUpperCase()}`;
}

function percent(offset) {
  return `${Number((offset * 100).toFixed(6))}%`;
}

/** The ribbon paths' bounds padded by 1 unit, matching the optical stroke caps. */
function inkViewBox(paths) {
  let minX = Infinity;
  let maxX = -Infinity;
  let minY = Infinity;
  let maxY = -Infinity;
  for (const path of paths) {
    for (const subpath of parsePath(path.d)) {
      for (const [x, y] of subpath) {
        minX = Math.min(minX, x);
        maxX = Math.max(maxX, x);
        minY = Math.min(minY, y);
        maxY = Math.max(maxY, y);
      }
    }
  }
  if (maxX < minX || maxY < minY) throw new Error('easyhub-ribbon.svg has no path points');
  const left = Math.floor(minX) - 1;
  const top = Math.floor(minY) - 1;
  return `${left} ${top} ${Math.ceil(maxX) + 1 - left} ${Math.ceil(maxY) + 1 - top}`;
}

function gradientShortId(svgId, where) {
  const short = GRADIENT_IDS[svgId];
  if (short === undefined) throw new Error(`easyhub-ribbon.svg ${where} uses unmapped gradient ${svgId}`);
  return short;
}

function ribbonData() {
  const svg = parseSvg('easyhub-ribbon.svg');
  const gradients = [];
  for (const [svgId, gradient] of svg.gradients) {
    const id = GRADIENT_IDS[svgId];
    if (id === undefined) continue;
    gradients.push({
      id,
      x1: String(gradient.x1),
      y1: String(gradient.y1),
      x2: String(gradient.x2),
      y2: String(gradient.y2),
      stops: gradient.stops.map((stop) => {
        const entry = { offset: percent(stop.offset), color: hexColor(stop.color) };
        if (stop.opacity !== 1) entry.opacity = String(stop.opacity);
        return entry;
      }),
    });
  }
  const paths = [];
  for (const element of svg.elements) {
    if (element.kind !== 'path') {
      throw new Error(`easyhub-ribbon.svg has unsupported <${element.kind}> in the ribbon group`);
    }
    const path = { d: element.d.replace(/\s+/g, ' ').trim() };
    if (element.fill) path.fill = gradientShortId(element.fill, 'path fill');
    if (element.stroke) {
      path.stroke = gradientShortId(element.stroke, 'path stroke');
      if (!(element.strokeWidth > 0)) throw new Error('easyhub-ribbon.svg has a stroke with no stroke-width');
      path.strokeWidth = String(element.strokeWidth);
      if (element.linecap === 'round') path.strokeLinecap = 'round';
      else if (element.linecap !== 'butt') {
        throw new Error(`easyhub-ribbon.svg uses unsupported stroke-linecap ${element.linecap}`);
      }
    }
    if (!path.fill && !path.stroke) throw new Error('easyhub-ribbon.svg has an unpainted path');
    paths.push(path);
  }
  if (paths.length === 0) throw new Error('easyhub-ribbon.svg has no paths');
  return { viewBox: svg.viewBox.join(' '), ink: inkViewBox(paths), gradients, paths };
}

function renderModule() {
  const { viewBox, ink, gradients, paths } = ribbonData();
  const lines = [
    '// GENERATED FILE — do not edit by hand: run scripts/generate-ribbon-ts.mjs.',
    '// Geometry and paint stops of the ribbon EH artwork in design/brand/easyhub-ribbon.svg.',
    '// Kept as data so the renderer (JSX) and the computer-use overlay (HTML string)',
    '// draw the same paths and gradients from one owner.',
    `export const EASYHUB_RIBBON_VIEWBOX = ${quote(viewBox)};`,
    '// WHY: The optical highlight strokes end at the path bounds; pad the cropped',
    '// box by 1 unit so their round caps are not clipped.',
    `export const EASYHUB_RIBBON_INK_VIEWBOX = ${quote(ink)};`,
    '',
    'export type RibbonGradient = {',
    `  id: ${gradients.map((gradient) => quote(gradient.id)).join(' | ')};`,
    '  x1: string;',
    '  y1: string;',
    '  x2: string;',
    '  y2: string;',
    '  stops: readonly { offset: string; color: string; opacity?: string }[];',
    '};',
    '',
    'export const EASYHUB_RIBBON_GRADIENTS: readonly RibbonGradient[] = [',
  ];
  for (const gradient of gradients) {
    lines.push('  {');
    lines.push(`    id: ${quote(gradient.id)},`);
    lines.push(`    x1: ${quote(gradient.x1)},`);
    lines.push(`    y1: ${quote(gradient.y1)},`);
    lines.push(`    x2: ${quote(gradient.x2)},`);
    lines.push(`    y2: ${quote(gradient.y2)},`);
    lines.push('    stops: [');
    for (const stop of gradient.stops) {
      const opacity = stop.opacity === undefined ? '' : `, opacity: ${quote(stop.opacity)}`;
      lines.push(`      { offset: ${quote(stop.offset)}, color: ${quote(stop.color)}${opacity} },`);
    }
    lines.push('    ],');
    lines.push('  },');
  }
  lines.push('];', '', 'export type RibbonPath = {', '  d: string;');
  lines.push("  fill?: RibbonGradient['id'];");
  lines.push("  stroke?: RibbonGradient['id'];");
  lines.push('  strokeWidth?: string;');
  lines.push("  strokeLinecap?: 'round';");
  lines.push('};', '', 'export const EASYHUB_RIBBON_PATHS: readonly RibbonPath[] = [');
  for (const path of paths) {
    lines.push('  {');
    lines.push(`    d: ${quote(path.d)},`);
    if (path.fill !== undefined) lines.push(`    fill: ${quote(path.fill)},`);
    if (path.stroke !== undefined) {
      lines.push(`    stroke: ${quote(path.stroke)},`);
      lines.push(`    strokeWidth: ${quote(path.strokeWidth)},`);
      if (path.strokeLinecap !== undefined) lines.push(`    strokeLinecap: ${quote(path.strokeLinecap)},`);
    }
    lines.push('  },');
  }
  lines.push('];', '');
  return lines.join('\n');
}

function firstDifference(current, expected) {
  const left = current.split('\n');
  const right = expected.split('\n');
  for (let index = 0; index < Math.max(left.length, right.length); index += 1) {
    if (left[index] === right[index]) continue;
    return `line ${index + 1}: committed ${JSON.stringify(left[index] ?? '<missing>')} vs generated ${JSON.stringify(right[index] ?? '<missing>')}`;
  }
  return 'line endings differ';
}

const check = process.argv.includes('--check');
const expected = renderModule();
let current = null;
try {
  current = readFileSync(target, 'utf8');
} catch {}
const upToDate = current?.replaceAll('\r\n', '\n') === expected;
if (upToDate) process.exit(0);
if (check) {
  console.error(`${fileURLToPath(target)} is out of date (${firstDifference(current ?? '', expected)})`);
  process.exit(1);
}
writeFileSync(target, expected);
