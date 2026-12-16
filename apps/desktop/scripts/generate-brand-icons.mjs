import { deflateSync } from 'node:zlib';
import { existsSync } from 'node:fs';
import { mkdir, writeFile } from 'node:fs/promises';
import { fileURLToPath } from 'node:url';
import { parsePath, parseSvg } from './brand-svg.mjs';

const iconSizes = [16, 24, 32, 48, 64, 128, 256];
// The EasyHub mark (design/brand): the ribbon EH logo as a vector master.
// The masters are SVGs, not raster images: easyhub.svg is the midnight
// obsidian squircle tile with the gradient ribbon, easyhub-ribbon.svg is the
// ribbon alone on a transparent canvas. This generator renders them in pure
// Node (no rsvg-convert, no ImageMagick) so the brand-icons test can run the
// same render on any machine, including CI. Nothing here is hand-drawn:
// change the masters, run this, commit the files.
//
// The renderer supports only the SVG subset the masters use, and fails closed
// on anything else: linearGradient (userSpaceOnUse) with stop-color /
// stop-opacity, rect (rounded, fill or stroke), path (M/L/C/A/Z, absolute,
// nonzero fill, gradient fill or stroke), and one rounded-rect clipPath. If a
// master starts using a feature outside this subset, extend the renderer
// first; do not silently drop the element.
const GRID = 1024;
const SS = 2;
const MASTER_PX = GRID * SS;
// The adaptive-icon foreground layer keeps the ribbon inside the 66% safe zone
// of its canvas (the Android 108dp layer's 66dp safe zone).
const SAFE_ZONE = 0.66;

let crcTable;
function crc32(buffer) {
  crcTable ??= Array.from({ length: 256 }, (_, n) => {
    let c = n;
    for (let k = 0; k < 8; k += 1) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
    return c >>> 0;
  });
  let crc = 0xffffffff;
  for (const byte of buffer) crc = crcTable[(crc ^ byte) & 0xff] ^ (crc >>> 8);
  return (crc ^ 0xffffffff) >>> 0;
}

function chunk(type, data) {
  const name = Buffer.from(type, 'ascii');
  const result = Buffer.alloc(data.length + 12);
  result.writeUInt32BE(data.length, 0);
  name.copy(result, 4);
  data.copy(result, 8);
  result.writeUInt32BE(crc32(Buffer.concat([name, data])), data.length + 8);
  return result;
}

function encodePng(size, rgba, opaque = false) {
  const channels = opaque ? 3 : 4;
  const ihdr = Buffer.alloc(13);
  ihdr.writeUInt32BE(size, 0);
  ihdr.writeUInt32BE(size, 4);
  ihdr.set([8, opaque ? 2 : 6, 0, 0, 0], 8);

  const scanlines = Buffer.alloc((size * channels + 1) * size);
  for (let y = 0; y < size; y += 1) {
    const row = y * (size * channels + 1) + 1;
    if (opaque) {
      for (let x = 0; x < size; x += 1) rgba.copy(scanlines, row + x * 3, (y * size + x) * 4, (y * size + x) * 4 + 3);
    } else {
      rgba.copy(scanlines, row, y * size * 4, (y + 1) * size * 4);
    }
  }

  return Buffer.concat([
    Buffer.from('89504e470d0a1a0a', 'hex'),
    chunk('IHDR', ihdr),
    chunk('IDAT', deflateSync(scanlines, { level: 9 })),
    chunk('IEND', Buffer.alloc(0)),
  ]);
}

// ---------------------------------------------------------------------------
// Rasterizer: premultiplied float buffer, supersampled, area-averaged down
// ---------------------------------------------------------------------------

/** Evaluate a userSpaceOnUse linear gradient at SVG point (x, y). Returns [r, g, b, a] in 0..1. */
function gradientAt(grad, x, y) {
  const dx = grad.x2 - grad.x1;
  const dy = grad.y2 - grad.y1;
  const len2 = dx * dx + dy * dy;
  let t = len2 === 0 ? 0 : ((x - grad.x1) * dx + (y - grad.y1) * dy) / len2;
  t = Math.max(0, Math.min(1, t));
  const { stops } = grad;
  let a = stops[0];
  let b = stops.at(-1);
  for (let s = 0; s < stops.length - 1; s += 1) {
    if (t >= stops[s].offset && t <= stops[s + 1].offset) {
      a = stops[s];
      b = stops[s + 1];
      break;
    }
  }
  const span = b.offset - a.offset;
  const f = span === 0 ? 0 : (t - a.offset) / span;
  const r = (a.color[0] + (b.color[0] - a.color[0]) * f) / 255;
  const g = (a.color[1] + (b.color[1] - a.color[1]) * f) / 255;
  const bl = (a.color[2] + (b.color[2] - a.color[2]) * f) / 255;
  return [r, g, bl, a.opacity + (b.opacity - a.opacity) * f];
}

// Scanline nonzero fill of flattened polygons. paint(xSvg, ySvg, coverage)
// is called once per covered supersampled pixel with the pixel's SVG coords.
function scanlineFill(subpaths, width, height, scale, tx, ty, paint) {
  for (const points of subpaths) {
    const edges = [];
    const n = points.length;
    const closed = points.closed;
    const count = closed ? n : n - 1;
    let minY = Infinity;
    let maxY = -Infinity;
    for (let i = 0; i < count; i += 1) {
      const [x0, y0] = points[i];
      const [x1, y1] = points[(i + 1) % n];
      if (y0 === y1) continue;
      edges.push([x0, y0, x1, y1]);
      minY = Math.min(minY, y0, y1);
      maxY = Math.max(maxY, y0, y1);
    }
    if (edges.length === 0) continue;
    const row0 = Math.max(0, Math.floor(minY * scale + ty));
    const row1 = Math.min(height - 1, Math.ceil(maxY * scale + ty));
    for (let row = row0; row <= row1; row += 1) {
      const ySvg = (row + 0.5 - ty) / scale;
      const crossings = [];
      for (const [x0, y0, x1, y1] of edges) {
        if ((y0 <= ySvg && ySvg < y1) || (y1 <= ySvg && ySvg < y0)) {
          crossings.push([x0 + ((ySvg - y0) * (x1 - x0)) / (y1 - y0), y0 < y1 ? 1 : -1]);
        }
      }
      if (crossings.length === 0) continue;
      crossings.sort((p, q) => p[0] - q[0]);
      let winding = 0;
      for (let c = 0; c < crossings.length - 1; c += 1) {
        winding += crossings[c][1];
        if (winding === 0) continue;
        const xStart = crossings[c][0];
        const xEnd = crossings[c + 1][0];
        const px0 = Math.max(0, Math.ceil(xStart * scale + tx - 0.5));
        const px1 = Math.min(width - 1, Math.floor(xEnd * scale + tx - 0.5));
        for (let px = px0; px <= px1; px += 1) {
          paint((px + 0.5 - tx) / scale, ySvg, row * width + px);
        }
      }
    }
  }
}

// Signed distance to a rounded rect (negative inside), in buffer pixels.
function roundedRectSdf(px, py, x, y, w, h, r) {
  const cx = x + w / 2;
  const cy = y + h / 2;
  const qx = Math.abs(px - cx) - (w / 2 - r);
  const qy = Math.abs(py - cy) - (h / 2 - r);
  const ox = Math.max(qx, 0);
  const oy = Math.max(qy, 0);
  return Math.hypot(ox, oy) + Math.min(Math.max(qx, qy), 0) - r;
}

function paintRect(buf, width, height, scale, tx, ty, svg, el) {
  const x0 = Math.max(0, Math.floor(el.x * scale + tx));
  const x1 = Math.min(width - 1, Math.ceil((el.x + el.width) * scale + tx));
  const y0 = Math.max(0, Math.floor(el.y * scale + ty));
  const y1 = Math.min(height - 1, Math.ceil((el.y + el.height) * scale + ty));
  const rx = el.rx * scale;
  const rect = {
    x: el.x * scale + tx,
    y: el.y * scale + ty,
    w: el.width * scale,
    h: el.height * scale,
    r: rx,
  };
  const halfStroke = (el.strokeWidth * scale) / 2;
  for (let py = y0; py <= y1; py += 1) {
    for (let px = x0; px <= x1; px += 1) {
      const sdf = roundedRectSdf(px + 0.5, py + 0.5, rect.x, rect.y, rect.w, rect.h, rect.r);
      const offset = (py * width + px) * 4;
      const svgX = (px + 0.5 - tx) / scale;
      const svgY = (py + 0.5 - ty) / scale;
      if (el.fill) {
        const coverage = Math.max(0, Math.min(1, 0.5 - sdf));
        if (coverage > 0) {
          const [r, g, b, a] = gradientAt(svg.gradients.get(el.fill), svgX, svgY);
          const sa = a * coverage;
          buf[offset] = r * sa + buf[offset] * (1 - sa);
          buf[offset + 1] = g * sa + buf[offset + 1] * (1 - sa);
          buf[offset + 2] = b * sa + buf[offset + 2] * (1 - sa);
          buf[offset + 3] = sa + buf[offset + 3] * (1 - sa);
        }
      }
      if (el.stroke) {
        const coverage = Math.max(0, Math.min(1, 0.5 - (Math.abs(sdf) - halfStroke)));
        if (coverage > 0) {
          const [r, g, b, a] = gradientAt(svg.gradients.get(el.stroke), svgX, svgY);
          const sa = a * coverage;
          buf[offset] = r * sa + buf[offset] * (1 - sa);
          buf[offset + 1] = g * sa + buf[offset + 1] * (1 - sa);
          buf[offset + 2] = b * sa + buf[offset + 2] * (1 - sa);
          buf[offset + 3] = sa + buf[offset + 3] * (1 - sa);
        }
      }
    }
  }
}

// Build stroke geometry (round caps/joins) as polygons for the scanline fill.
function strokePolygons(points, closed, halfWidth) {
  const polys = [];
  const n = points.length;
  const segCount = closed ? n : n - 1;
  for (let i = 0; i < segCount; i += 1) {
    const [x0, y0] = points[i];
    const [x1, y1] = points[(i + 1) % n];
    const dx = x1 - x0;
    const dy = y1 - y0;
    const len = Math.hypot(dx, dy);
    if (len === 0) continue;
    const nx = (-dy / len) * halfWidth;
    const ny = (dx / len) * halfWidth;
    const quad = [
      [x0 + nx, y0 + ny],
      [x1 + nx, y1 + ny],
      [x1 - nx, y1 - ny],
      [x0 - nx, y0 - ny],
    ];
    quad.closed = true;
    polys.push(quad);
  }
  const circleAt = (cx, cy) => {
    const poly = [];
    for (let s = 0; s < 16; s += 1) {
      const a = (s / 16) * 2 * Math.PI;
      poly.push([cx + Math.cos(a) * halfWidth, cy + Math.sin(a) * halfWidth]);
    }
    poly.closed = true;
    return poly;
  };
  if (closed) {
    for (const [x, y] of points) polys.push(circleAt(x, y));
  } else {
    polys.push(circleAt(points[0][0], points[0][1]));
    polys.push(circleAt(points.at(-1)[0], points.at(-1)[1]));
    for (let i = 1; i < n - 1; i += 1) polys.push(circleAt(points[i][0], points[i][1]));
  }
  return polys;
}

function paintPath(buf, width, height, scale, tx, ty, svg, el) {
  const subpaths = parsePath(el.d);
  if (el.fill) {
    const grad = svg.gradients.get(el.fill);
    scanlineFill(subpaths, width, height, scale, tx, ty, (svgX, svgY, index) => {
      const [r, g, b, a] = gradientAt(grad, svgX, svgY);
      const offset = index * 4;
      buf[offset] = r * a + buf[offset] * (1 - a);
      buf[offset + 1] = g * a + buf[offset + 1] * (1 - a);
      buf[offset + 2] = b * a + buf[offset + 2] * (1 - a);
      buf[offset + 3] = a + buf[offset + 3] * (1 - a);
    });
  }
  if (el.stroke) {
    if (el.linecap !== 'round') throw new Error(`stroke-linecap ${el.linecap} is not supported`);
    const grad = svg.gradients.get(el.stroke);
    const half = el.strokeWidth / 2;
    const polys = [];
    for (const sub of subpaths) polys.push(...strokePolygons(sub, sub.closed, half));
    scanlineFill(polys, width, height, scale, tx, ty, (svgX, svgY, index) => {
      const [r, g, b, a] = gradientAt(grad, svgX, svgY);
      const offset = index * 4;
      buf[offset] = r * a + buf[offset] * (1 - a);
      buf[offset + 1] = g * a + buf[offset + 1] * (1 - a);
      buf[offset + 2] = b * a + buf[offset + 2] * (1 - a);
      buf[offset + 3] = a + buf[offset + 3] * (1 - a);
    });
  }
}

/** Render an SVG master into a premultiplied float buffer at MASTER_PX. */
function renderSvg(svg, { scale, tx, ty }) {
  const width = MASTER_PX;
  const height = MASTER_PX;
  const buf = new Float32Array(width * height * 4);
  for (const el of svg.elements) {
    if (el.kind === 'rect') paintRect(buf, width, height, scale, tx, ty, svg, el);
    else paintPath(buf, width, height, scale, tx, ty, svg, el);
  }
  if (svg.clip) {
    const { x, y, width: w, height: h, rx } = svg.clip;
    const rect = { x: x * scale + tx, y: y * scale + ty, w: w * scale, h: h * scale, r: rx * scale };
    for (let py = 0; py < height; py += 1) {
      for (let px = 0; px < width; px += 1) {
        const sdf = roundedRectSdf(px + 0.5, py + 0.5, rect.x, rect.y, rect.w, rect.h, rect.r);
        if (sdf > 0.5) {
          const offset = (py * width + px) * 4;
          buf[offset] = 0;
          buf[offset + 1] = 0;
          buf[offset + 2] = 0;
          buf[offset + 3] = 0;
        }
      }
    }
  }
  return buf;
}

// ---------------------------------------------------------------------------
// Masters: one 2048px premultiplied render per shape family, downsampled
// ---------------------------------------------------------------------------

const tileSvg = parseSvg('easyhub.svg');
const ribbonSvg = parseSvg('easyhub-ribbon.svg');
const tileScale = MASTER_PX / tileSvg.viewBox[2];
const tileMaster = renderSvg(tileSvg, { scale: tileScale, tx: 0, ty: 0 });

/** The ribbon's bounds in SVG coords, measured from its flattened paths. */
function ribbonBoundsSvg() {
  let minX = Infinity;
  let maxX = -Infinity;
  let minY = Infinity;
  let maxY = -Infinity;
  for (const el of ribbonSvg.elements) {
    if (el.kind !== 'path') continue;
    for (const sub of parsePath(el.d)) {
      for (const [x, y] of sub) {
        minX = Math.min(minX, x);
        maxX = Math.max(maxX, x);
        minY = Math.min(minY, y);
        maxY = Math.max(maxY, y);
      }
    }
  }
  if (maxX < minX) throw new Error('easyhub-ribbon.svg has no path points');
  return { minX, maxX, minY, maxY, cx: (minX + maxX) / 2, cy: (minY + maxY) / 2 };
}

const ribbonBounds = ribbonBoundsSvg();
const ribbonScale = (SAFE_ZONE * MASTER_PX) / (ribbonBounds.maxX - ribbonBounds.minX);
const ribbonMaster = renderSvg(ribbonSvg, {
  scale: ribbonScale,
  tx: MASTER_PX / 2 - ribbonBounds.cx * ribbonScale,
  ty: MASTER_PX / 2 - ribbonBounds.cy * ribbonScale,
});

// Full-bleed tile: the tile's background gradient extended across the whole
// canvas, with the rendered tile composited over it.
const fullMaster = new Float32Array(MASTER_PX * MASTER_PX * 4);
{
  const bgGrad = tileSvg.gradients.get('bg-grad');
  if (!bgGrad) throw new Error('easyhub.svg has no bg-grad gradient for the full-bleed tile');
  for (let py = 0; py < MASTER_PX; py += 1) {
    for (let px = 0; px < MASTER_PX; px += 1) {
      const [r, g, b, a] = gradientAt(bgGrad, (px + 0.5) / tileScale, (py + 0.5) / tileScale);
      const offset = (py * MASTER_PX + px) * 4;
      fullMaster[offset] = r * a;
      fullMaster[offset + 1] = g * a;
      fullMaster[offset + 2] = b * a;
      fullMaster[offset + 3] = a;
    }
  }
  for (let i = 0; i < fullMaster.length; i += 4) {
    const sa = tileMaster[i + 3];
    const inv = 1 - sa;
    fullMaster[i] = tileMaster[i] + fullMaster[i] * inv;
    fullMaster[i + 1] = tileMaster[i + 1] + fullMaster[i + 1] * inv;
    fullMaster[i + 2] = tileMaster[i + 2] + fullMaster[i + 2] * inv;
    fullMaster[i + 3] = sa + fullMaster[i + 3] * inv;
  }
}

/** Area-average downsample of a premultiplied float master to an RGBA buffer. */
function downsample(master, size) {
  const out = Buffer.alloc(size * size * 4);
  const scale = MASTER_PX / size;
  for (let y = 0; y < size; y += 1) {
    const y0 = y * scale;
    const y1 = (y + 1) * scale;
    const sy0 = Math.floor(y0);
    const sy1 = Math.min(MASTER_PX, Math.ceil(y1));
    for (let x = 0; x < size; x += 1) {
      const x0 = x * scale;
      const x1 = (x + 1) * scale;
      const sx0 = Math.floor(x0);
      const sx1 = Math.min(MASTER_PX, Math.ceil(x1));
      let red = 0;
      let green = 0;
      let blue = 0;
      let alpha = 0;
      let weight = 0;
      for (let sy = sy0; sy < sy1; sy += 1) {
        const wy = Math.min(y1, sy + 1) - Math.max(y0, sy);
        for (let sx = sx0; sx < sx1; sx += 1) {
          const wx = Math.min(x1, sx + 1) - Math.max(x0, sx);
          const w = wx * wy;
          const offset = (sy * MASTER_PX + sx) * 4;
          red += master[offset] * w;
          green += master[offset + 1] * w;
          blue += master[offset + 2] * w;
          alpha += master[offset + 3] * w;
          weight += w;
        }
      }
      const offset = (y * size + x) * 4;
      const a = alpha / weight;
      out[offset] = a > 0 ? Math.round((red / weight / a) * 255) : 0;
      out[offset + 1] = a > 0 ? Math.round((green / weight / a) * 255) : 0;
      out[offset + 2] = a > 0 ? Math.round((blue / weight / a) * 255) : 0;
      out[offset + 3] = Math.round(a * 255);
    }
  }
  return out;
}

// shape: 'rounded' / 'rounded-flat' (the squircle tile as drawn), 'circle' /
// 'full' (the full-bleed tile; the OS masks mobile icons), or 'none' (the
// adaptive-icon foreground layer: the ribbon alone on a transparent canvas,
// fitted to the safe zone).
function renderIcon(size, { shape = 'rounded' } = {}) {
  if (shape === 'none') return downsample(ribbonMaster, size);
  if (shape === 'circle') {
    const rgba = downsample(fullMaster, size);
    for (let y = 0; y < size; y += 1) {
      for (let x = 0; x < size; x += 1) {
        if (Math.hypot(x + 0.5 - size / 2, y + 0.5 - size / 2) > size / 2) {
          const offset = (y * size + x) * 4;
          rgba[offset] = 0;
          rgba[offset + 1] = 0;
          rgba[offset + 2] = 0;
          rgba[offset + 3] = 0;
        }
      }
    }
    return rgba;
  }
  if (shape === 'full') return downsample(fullMaster, size);
  return downsample(tileMaster, size);
}

const pngEntries = iconSizes.map((size) => ({ size, png: encodePng(size, renderIcon(size)) }));
const icoHeaderSize = 6 + pngEntries.length * 16;
const ico = Buffer.alloc(icoHeaderSize);
ico.writeUInt16LE(0, 0);
ico.writeUInt16LE(1, 2);
ico.writeUInt16LE(pngEntries.length, 4);

let offset = icoHeaderSize;
for (const [index, entry] of pngEntries.entries()) {
  const entryOffset = 6 + index * 16;
  ico[entryOffset] = entry.size === 256 ? 0 : entry.size;
  ico[entryOffset + 1] = entry.size === 256 ? 0 : entry.size;
  ico.writeUInt16LE(1, entryOffset + 4);
  ico.writeUInt16LE(32, entryOffset + 6);
  ico.writeUInt32LE(entry.png.length, entryOffset + 8);
  ico.writeUInt32LE(offset, entryOffset + 12);
  offset += entry.png.length;
}

// macOS lays app icons on a 1024 grid with the tile inset to 824 (Big Sur
// template). A full-bleed tile looks oversized next to every other Dock icon.
// The 16 px slot (icon_16x16) takes the tile on the full canvas: an 824/1024
// inset would leave a 13 px tile. Every other size keeps the inset master.
function renderMacIcon(size) {
  if (size === 16) return renderIcon(16);
  const body = Math.round((size * 824) / 1024);
  const inset = Math.floor((size - body) / 2);
  const tileRgba = renderIcon(body);
  const rgba = Buffer.alloc(size * size * 4);
  for (let y = 0; y < body; y += 1) {
    tileRgba.copy(rgba, ((y + inset) * size + inset) * 4, y * body * 4, (y + 1) * body * 4);
  }
  return rgba;
}

// ICNS: 'icns' + total length, then one PNG per OSType (@2x types share the
// pixel size of the next 1x type).
const macPngs = new Map([16, 32, 64, 128, 256, 512, 1024].map((size) => [size, encodePng(size, renderMacIcon(size))]));
const icnsEntries = [
  ['icp4', 16],
  ['icp5', 32],
  ['ic11', 32],
  ['ic12', 64],
  ['ic07', 128],
  ['ic13', 256],
  ['ic08', 256],
  ['ic14', 512],
  ['ic09', 512],
  ['ic10', 1024],
].map(([type, size]) => {
  const png = macPngs.get(size);
  const header = Buffer.alloc(8);
  header.write(type, 0, 'ascii');
  header.writeUInt32BE(png.length + 8, 4);
  return Buffer.concat([header, png]);
});
const icnsBody = Buffer.concat(icnsEntries);
const icnsHeader = Buffer.alloc(8);
icnsHeader.write('icns', 0, 'ascii');
icnsHeader.writeUInt32BE(icnsBody.length + 8, 4);

const buildDir = fileURLToPath(new URL('../build/', import.meta.url));
await mkdir(buildDir, { recursive: true });
await writeFile(`${buildDir}/easyhub.ico`, Buffer.concat([ico, ...pngEntries.map(({ png }) => png)]));
await writeFile(`${buildDir}/easyhub.png`, pngEntries.at(-1).png);
await writeFile(`${buildDir}/icon.icns`, Buffer.concat([icnsHeader, icnsBody]));
// The Linux hicolor sizes (electron-builder.yml, linux.icon) are the same frames as the .ico.
await mkdir(`${buildDir}/icons`, { recursive: true });
for (const { size, png } of pngEntries) await writeFile(`${buildDir}/icons/${size}x${size}.png`, png);
// Mobile / PWA outputs: same drawing, shape left to the OS where possible. The adaptive foreground is the ribbon
// alone, fitted to the safe zone.
const mobileRoot = fileURLToPath(new URL('../../mobile/', import.meta.url));
const androidRes = `${mobileRoot}android/app/src/main/res`;
const publicDir = fileURLToPath(new URL('../src/renderer/public/', import.meta.url));
const androidDensities = [
  ['ldpi', 36, 81],
  ['mdpi', 48, 108],
  ['hdpi', 72, 162],
  ['xhdpi', 96, 216],
  ['xxhdpi', 144, 324],
  ['xxxhdpi', 192, 432],
];
// The desktop-only FastDirect snapshot has no apps/mobile; skip mobile outputs there.
const hasMobile = existsSync(mobileRoot);
for (const [density, legacySize, foregroundSize] of hasMobile ? androidDensities : []) {
  const dir = `${androidRes}/mipmap-${density}`;
  await writeFile(`${dir}/ic_launcher.png`, encodePng(legacySize, renderIcon(legacySize, { shape: 'rounded-flat' })));
  await writeFile(`${dir}/ic_launcher_round.png`, encodePng(legacySize, renderIcon(legacySize, { shape: 'circle' })));
  await writeFile(
    `${dir}/ic_launcher_foreground.png`,
    encodePng(foregroundSize, renderIcon(foregroundSize, { shape: 'none' }))
  );
}
if (hasMobile) {
  await writeFile(
    `${mobileRoot}ios/App/App/Assets.xcassets/AppIcon.appiconset/AppIcon-512@2x.png`,
    encodePng(1024, renderIcon(1024, { shape: 'full' }), true)
  );
}
await writeFile(`${publicDir}easyhub-192.png`, encodePng(192, renderIcon(192, { shape: 'full' }), true));
await writeFile(`${publicDir}easyhub-512.png`, encodePng(512, renderIcon(512, { shape: 'full' }), true));
console.log(`BRAND_ICONS=EasyHub; ICO_BYTES=${offset}; ICNS_BYTES=${icnsBody.length + 8}`);
