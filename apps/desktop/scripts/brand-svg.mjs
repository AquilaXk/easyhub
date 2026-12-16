// Bounded, fail-closed SVG parser for the brand masters in design/brand.
// Shared by the raster icon generator and the ribbon data generator so both
// read the masters through one parser.
import { readFileSync } from 'node:fs';

const brandDir = new URL('../../../design/brand/', import.meta.url);

// ---------------------------------------------------------------------------
// SVG parsing (bounded subset, fail-closed)
// ---------------------------------------------------------------------------

function parseAttrs(text) {
  const attrs = new Map();
  for (const match of text.matchAll(/([\w-]+)="([^"]*)"/g)) attrs.set(match[1], match[2]);
  return attrs;
}

function parseColor(value) {
  const match = /^#([0-9a-fA-F]{6})$/.exec(value);
  if (!match) throw new Error(`unsupported colour ${value}`);
  const n = Number.parseInt(match[1], 16);
  return [(n >> 16) & 0xff, (n >> 8) & 0xff, n & 0xff];
}

function parseNumber(value, what) {
  const n = Number(value);
  if (!Number.isFinite(n)) throw new Error(`bad ${what}: ${value}`);
  return n;
}

/** Parse an SVG master into gradients, a clip rect, and draw elements. */
export function parseSvg(file) {
  const text = readFileSync(new URL(file, brandDir), 'utf-8').replace(/<!--[\s\S]*?-->/g, '');
  const svgMatch = /<svg\b([^>]*)>/.exec(text);
  if (!svgMatch) throw new Error(`${file} has no <svg> root`);
  const svgAttrs = parseAttrs(svgMatch[1]);
  const viewBox = (svgAttrs.get('viewBox') ?? '')
    .split(/[\s,]+/)
    .filter(Boolean)
    .map((v) => parseNumber(v, 'viewBox'));
  if (viewBox.length !== 4) throw new Error(`${file} needs a 4-number viewBox`);

  const gradients = new Map();
  for (const match of text.matchAll(/<linearGradient\b([^>]*)>([\s\S]*?)<\/linearGradient>/g)) {
    const attrs = parseAttrs(match[1]);
    const id = attrs.get('id');
    if (!id) throw new Error(`${file} has a linearGradient without id`);
    if (attrs.get('gradientUnits') !== 'userSpaceOnUse') {
      throw new Error(`${file} gradient ${id} must use gradientUnits="userSpaceOnUse"`);
    }
    const stops = [];
    for (const stop of match[2].matchAll(/<stop\b([^>]*?)\/?>/g)) {
      const s = parseAttrs(stop[1]);
      const offset = s.get('offset') ?? '';
      const pct = offset.endsWith('%')
        ? parseNumber(offset.slice(0, -1), 'stop offset') / 100
        : parseNumber(offset, 'stop offset');
      if (pct < 0 || pct > 1) throw new Error(`${file} gradient ${id} has out-of-range stop offset ${offset}`);
      stops.push({
        offset: pct,
        color: parseColor(s.get('stop-color') ?? '#000000'),
        opacity: s.has('stop-opacity') ? parseNumber(s.get('stop-opacity'), 'stop-opacity') : 1,
      });
    }
    if (stops.length < 2) throw new Error(`${file} gradient ${id} needs at least two stops`);
    stops.sort((a, b) => a.offset - b.offset);
    gradients.set(id, {
      x1: parseNumber(attrs.get('x1'), 'gradient x1'),
      y1: parseNumber(attrs.get('y1'), 'gradient y1'),
      x2: parseNumber(attrs.get('x2'), 'gradient x2'),
      y2: parseNumber(attrs.get('y2'), 'gradient y2'),
      stops,
    });
  }

  let clip = null;
  const clipMatch = /<clipPath\b[^>]*>([\s\S]*?)<\/clipPath>/.exec(text);
  if (clipMatch) {
    const rectMatch = /<rect\b([^>]*?)\/?>/.exec(clipMatch[1]);
    if (!rectMatch) throw new Error(`${file} clipPath has no rect`);
    const a = parseAttrs(rectMatch[1]);
    clip = {
      x: parseNumber(a.get('x'), 'clip x'),
      y: parseNumber(a.get('y'), 'clip y'),
      width: parseNumber(a.get('width'), 'clip width'),
      height: parseNumber(a.get('height'), 'clip height'),
      rx: parseNumber(a.get('rx') ?? '0', 'clip rx'),
    };
  }

  const groupMatch = /<g\b([^>]*)>([\s\S]*?)<\/g>/.exec(text);
  if (!groupMatch) throw new Error(`${file} has no <g> group`);
  const groupAttrs = parseAttrs(groupMatch[1]);
  if (groupAttrs.has('transform'))
    throw new Error(`${file} group uses a transform, which the renderer does not support`);
  if (groupAttrs.get('clip-path') && !clip) throw new Error(`${file} group references a clipPath that was not parsed`);

  const elements = [];
  const body = groupMatch[2];
  for (const match of body.matchAll(
    /<(rect|path|circle|ellipse|line|polygon|polyline|text|g|use|image)\b([^>]*?)(\/?)>/g
  )) {
    const [kind, attrText, selfClosing] = [match[1], match[2], match[3]];
    if (kind !== 'rect' && kind !== 'path')
      throw new Error(`${file} uses <${kind}>, which the renderer does not support`);
    if (!selfClosing) throw new Error(`${file} has a non-self-closing <${kind}>`);
    const a = parseAttrs(attrText);
    if (a.has('transform')) throw new Error(`${file} <${kind}> uses a transform, which the renderer does not support`);
    const paint = (value, what) => {
      if (value === undefined || value === 'none') return null;
      const url = /^url\(#([\w-]+)\)$/.exec(value);
      if (!url) throw new Error(`${file} ${what} must be none or url(#gradient), got ${value}`);
      if (!gradients.has(url[1])) throw new Error(`${file} references unknown gradient ${url[1]}`);
      return url[1];
    };
    if (kind === 'rect') {
      elements.push({
        kind,
        x: parseNumber(a.get('x'), 'rect x'),
        y: parseNumber(a.get('y'), 'rect y'),
        width: parseNumber(a.get('width'), 'rect width'),
        height: parseNumber(a.get('height'), 'rect height'),
        rx: parseNumber(a.get('rx') ?? '0', 'rect rx'),
        fill: paint(a.get('fill'), 'rect fill'),
        stroke: paint(a.get('stroke'), 'rect stroke'),
        strokeWidth: a.has('stroke-width') ? parseNumber(a.get('stroke-width'), 'stroke-width') : 0,
      });
    } else {
      elements.push({
        kind,
        d: a.get('d') ?? '',
        fill: paint(a.get('fill'), 'path fill'),
        stroke: paint(a.get('stroke'), 'path stroke'),
        strokeWidth: a.has('stroke-width') ? parseNumber(a.get('stroke-width'), 'stroke-width') : 0,
        linecap: a.get('stroke-linecap') ?? 'butt',
      });
      if (!elements.at(-1).d) throw new Error(`${file} has a path without d`);
    }
  }
  return { viewBox, gradients, clip: groupAttrs.has('clip-path') ? clip : null, elements };
}

// ---------------------------------------------------------------------------
// Path parsing and flattening (M/L/C/A/Z, absolute only)
// ---------------------------------------------------------------------------

export function parsePath(d) {
  const tokens = d.match(/[MLCAZ]|-?\d*\.?\d+(?:[eE][-+]?\d+)?/g);
  if (!tokens) throw new Error(`empty path d`);
  const subpaths = [];
  let current = null;
  let start = null;
  let i = 0;
  const num = () => {
    if (i >= tokens.length || /[MLCAZ]/.test(tokens[i]))
      throw new Error(`path d is missing a number near ${tokens.slice(Math.max(0, i - 2), i + 2).join(' ')}`);
    return Number(tokens[i++]);
  };
  const point = () => [num(), num()];
  while (i < tokens.length) {
    const cmd = tokens[i++];
    if (!/[MLCAZ]/.test(cmd)) throw new Error(`path d has an unexpected token ${cmd}`);
    if (cmd === 'Z') {
      if (current && start) {
        current.push([...start]);
        current.closed = true;
      }
      current = null;
      start = null;
      continue;
    }
    if (cmd === 'M') {
      const p = point();
      current = [p];
      current.closed = false;
      subpaths.push(current);
      start = p;
      while (i < tokens.length && !/[MLCAZ]/.test(tokens[i])) current.push(point());
      continue;
    }
    if (!current) throw new Error(`path d has ${cmd} before M`);
    if (cmd === 'L') {
      while (i < tokens.length && !/[MLCAZ]/.test(tokens[i])) current.push(point());
    } else if (cmd === 'C') {
      while (i < tokens.length && !/[MLCAZ]/.test(tokens[i])) {
        const [x1, y1] = point();
        const [x2, y2] = point();
        const [x, y] = point();
        const [x0, y0] = current.at(-1);
        for (let s = 1; s <= 32; s += 1) {
          const t = s / 32;
          const mt = 1 - t;
          current.push([
            mt * mt * mt * x0 + 3 * mt * mt * t * x1 + 3 * mt * t * t * x2 + t * t * t * x,
            mt * mt * mt * y0 + 3 * mt * mt * t * y1 + 3 * mt * t * t * y2 + t * t * t * y,
          ]);
        }
      }
    } else if (cmd === 'A') {
      while (i < tokens.length && !/[MLCAZ]/.test(tokens[i])) {
        const rx = num();
        const ry = num();
        const rotation = num();
        const largeArc = num();
        const sweep = num();
        const [x, y] = point();
        if (rotation !== 0) throw new Error('path arc with x-axis-rotation is not supported');
        flattenArc(current, rx, ry, largeArc, sweep, x, y);
      }
    }
  }
  return subpaths;
}

// Endpoint-to-centre arc conversion (SVG spec F.6.5), flattened to segments.
function flattenArc(current, rx, ry, largeArc, sweep, x, y) {
  const [x0, y0] = current.at(-1);
  if (rx === 0 || ry === 0) {
    current.push([x, y]);
    return;
  }
  const rxAbs = Math.abs(rx);
  const ryAbs = Math.abs(ry);
  const dx = (x0 - x) / 2;
  const dy = (y0 - y) / 2;
  const lambda = (dx * dx) / (rxAbs * rxAbs) + (dy * dy) / (ryAbs * ryAbs);
  const rxFix = lambda > 1 ? Math.sqrt(lambda) * rxAbs : rxAbs;
  const ryFix = lambda > 1 ? Math.sqrt(lambda) * ryAbs : ryAbs;
  const sign = largeArc === sweep ? -1 : 1;
  const num = rxFix * rxFix * ryFix * ryFix - rxFix * rxFix * dy * dy - ryFix * ryFix * dx * dx;
  const den = rxFix * rxFix * dy * dy + ryFix * ryFix * dx * dx;
  const factor = sign * Math.sqrt(Math.max(0, num / den));
  const cxp = (factor * rxFix * dy) / ryFix;
  const cyp = (-factor * ryFix * dx) / rxFix;
  const cx = cxp + (x0 + x) / 2;
  const cy = cyp + (y0 + y) / 2;
  const angle = (ux, uy, vx, vy) => {
    const dot = ux * vx + uy * vy;
    const len = Math.hypot(ux, uy) * Math.hypot(vx, vy);
    const a = Math.acos(Math.max(-1, Math.min(1, dot / len)));
    return ux * vy - uy * vx < 0 ? -a : a;
  };
  const theta1 = angle(1, 0, (dx - cxp) / rxFix, (dy - cyp) / ryFix);
  let dTheta = angle((dx - cxp) / rxFix, (dy - cyp) / ryFix, (-dx - cxp) / rxFix, (-dy - cyp) / ryFix);
  if (!sweep && dTheta > 0) dTheta -= 2 * Math.PI;
  if (sweep && dTheta < 0) dTheta += 2 * Math.PI;
  const steps = Math.max(2, Math.ceil(Math.abs(dTheta) / (Math.PI / 16)));
  for (let s = 1; s <= steps; s += 1) {
    const t = theta1 + (dTheta * s) / steps;
    current.push([cx + rxFix * Math.cos(t), cy + ryFix * Math.sin(t)]);
  }
}
