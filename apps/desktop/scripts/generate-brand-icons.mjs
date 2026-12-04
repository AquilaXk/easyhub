import { deflateSync } from 'node:zlib';
import { existsSync, readFileSync } from 'node:fs';
import { mkdir, writeFile } from 'node:fs/promises';
import { fileURLToPath } from 'node:url';

const iconSizes = [16, 24, 32, 48, 64, 128, 256];
const supersample = 4;
// The EasyHub mark (design/brand): a near-black tile with the white mark, drawn from the SVG masters of
// design/brand on their 1024 grid. Nothing here is hand-drawn: change the masters, run this, commit the files.
const tile = [10, 10, 10];
const ink = [255, 255, 255];
const GRID = 1024;
const TILE_RADIUS = 230;
// The 16 and 24 px frames come from the pixel-snapped 32 grid (design/brand/easyhub-icon.svg): the mark is wider
// (about 73% of the tile) and the h stem sits on whole pixels (2 px at 16, 3 px at 24).
const SMALL_GRID = 32;
const SMALL_RADIUS = 7;
const SMALL_STEM_LEFT = 14;
const SMALL_STEM_BASE = 26;
const SMALL_SIZES = new Set([16, 24]);
const brandDir = new URL('../../../design/brand/', import.meta.url);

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

/** The `d` of the first path of a master: the mark's outline (M L H V C Q Z, absolute, as fontTools writes it). */
function masterPath(file) {
  const svg = readFileSync(new URL(file, brandDir), 'utf8');
  const path = /<path[^>]* d="([^"]+)"/.exec(svg);
  if (!path) throw new Error(`${file} has no path`);
  return path[1];
}

/** A path as polygons: curves are cut into short straight pieces. */
function flatten(d) {
  const contours = [];
  let contour = null;
  let x = 0;
  let y = 0;
  let startX = 0;
  let startY = 0;
  const tokens = d.match(/[MLHVCQZ]|-?\d*\.?\d+(?:e[-+]?\d+)?/gi) ?? [];
  let at = 0;
  const number = () => Number(tokens[at++]);
  while (at < tokens.length) {
    const command = tokens[at++];
    if (command === 'M') {
      x = number();
      y = number();
      startX = x;
      startY = y;
      contour = [[x, y]];
      contours.push(contour);
    } else if (command === 'L' || command === 'H' || command === 'V') {
      if (command === 'L') [x, y] = [number(), number()];
      else if (command === 'H') x = number();
      else y = number();
      contour.push([x, y]);
    } else if (command === 'Q') {
      const [cx, cy, ex, ey] = [number(), number(), number(), number()];
      for (let step = 1; step <= 24; step += 1) {
        const t = step / 24;
        const u = 1 - t;
        contour.push([u * u * x + 2 * u * t * cx + t * t * ex, u * u * y + 2 * u * t * cy + t * t * ey]);
      }
      [x, y] = [ex, ey];
    } else if (command === 'C') {
      const [c1x, c1y, c2x, c2y, ex, ey] = [number(), number(), number(), number(), number(), number()];
      for (let step = 1; step <= 32; step += 1) {
        const t = step / 32;
        const u = 1 - t;
        contour.push([
          u * u * u * x + 3 * u * u * t * c1x + 3 * u * t * t * c2x + t * t * t * ex,
          u * u * u * y + 3 * u * u * t * c1y + 3 * u * t * t * c2y + t * t * t * ey,
        ]);
      }
      [x, y] = [ex, ey];
    } else if (command === 'Z') {
      [x, y] = [startX, startY];
    } else {
      throw new Error(`unsupported path command ${command}`);
    }
  }
  return contours;
}

/** A 0/1 mask of `size` x `size` samples: the nonzero fill of `contours` (on the 1024 grid), sampled at pixel centres. */
function fillMask(contours, size) {
  const mask = new Uint8Array(size * size);
  const edges = [];
  for (const contour of contours) {
    for (let i = 0; i < contour.length; i += 1) {
      const [x0, y0] = contour[i];
      const [x1, y1] = contour[(i + 1) % contour.length];
      if (y0 !== y1) edges.push([x0, y0, x1, y1]);
    }
  }
  const unit = GRID / size;
  for (let row = 0; row < size; row += 1) {
    const y = (row + 0.5) * unit;
    const crossings = [];
    for (const [x0, y0, x1, y1] of edges) {
      if (y0 <= y !== y1 <= y) crossings.push([x0 + ((y - y0) * (x1 - x0)) / (y1 - y0), y1 > y0 ? 1 : -1]);
    }
    crossings.sort((a, b) => a[0] - b[0]);
    let winding = 0;
    for (let i = 0; i < crossings.length - 1; i += 1) {
      winding += crossings[i][1];
      if (winding === 0) continue;
      const from = Math.max(0, Math.ceil(crossings[i][0] / unit - 0.5));
      const to = Math.min(size, Math.ceil(crossings[i + 1][0] / unit - 0.5));
      mask.fill(1, row * size + from, row * size + Math.max(from, to));
    }
  }
  return mask;
}

const marks = new Map();
/** The mark of a master as polygons, read once. */
function markContours(file) {
  if (!marks.has(file)) marks.set(file, flatten(masterPath(file)));
  return marks.get(file);
}

/**
 * The small variant's outline on the 1024 grid, scaled for `size` px and nudged by at most half a pixel so the h
 * stem's left edge and the baseline land on pixel boundaries (at 16 px the scale is exactly 1/2 and no nudge is needed).
 */
function smallContours(size) {
  const scale = size / SMALL_GRID;
  const nudgeX = Math.round(SMALL_STEM_LEFT * scale) - SMALL_STEM_LEFT * scale;
  const nudgeY = Math.round(SMALL_STEM_BASE * scale) - SMALL_STEM_BASE * scale;
  const toGrid = GRID / size;
  return markContours('easyhub-icon.svg').map((contour) =>
    contour.map(([x, y]) => [(x * scale + nudgeX) * toGrid, (y * scale + nudgeY) * toGrid])
  );
}

function insideRoundedSquare(x, y, size, radiusRatio = TILE_RADIUS / GRID) {
  const radius = size * radiusRatio;
  const inset = size / 2 - radius;
  const dx = Math.max(Math.abs(x - size / 2) - inset, 0);
  const dy = Math.max(Math.abs(y - size / 2) - inset, 0);
  return dx * dx + dy * dy <= radius * radius;
}

// shape: 'rounded' / 'rounded-flat' (the master's tile with its rounded corners), 'circle' / 'full' (the OS
// masks mobile icons), or 'none' (the adaptive-icon foreground layer: white mark on a transparent canvas).
const shapeTests = {
  rounded: insideRoundedSquare,
  'rounded-flat': insideRoundedSquare,
  circle: (x, y, size) => Math.hypot(x - size / 2, y - size / 2) <= size / 2,
  full: () => true,
  none: () => true,
};

function renderIcon(size, { shape = 'rounded', small = false } = {}) {
  const highSize = size * supersample;
  const highPixels = new Uint8Array(highSize * highSize * 4);
  const contours = small
    ? smallContours(size)
    : markContours(shape === 'none' ? 'easyhub-icon-foreground-1024.svg' : 'easyhub-icon-1024.svg');
  const mark = fillMask(contours, highSize);
  const radiusRatio = small ? SMALL_RADIUS / SMALL_GRID : TILE_RADIUS / GRID;

  for (let y = 0; y < highSize; y += 1) {
    for (let x = 0; x < highSize; x += 1) {
      if (!shapeTests[shape]((x + 0.5) / supersample, (y + 0.5) / supersample, size, radiusRatio)) continue;
      const color = mark[y * highSize + x] ? ink : shape === 'none' ? null : tile;
      if (color) highPixels.set([...color, 255], (y * highSize + x) * 4);
    }
  }

  const rgba = Buffer.alloc(size * size * 4);
  const samples = supersample * supersample;
  for (let y = 0; y < size; y += 1) {
    for (let x = 0; x < size; x += 1) {
      let red = 0;
      let green = 0;
      let blue = 0;
      let alpha = 0;
      for (let sampleY = 0; sampleY < supersample; sampleY += 1) {
        for (let sampleX = 0; sampleX < supersample; sampleX += 1) {
          const highOffset = ((y * supersample + sampleY) * highSize + x * supersample + sampleX) * 4;
          red += highPixels[highOffset];
          green += highPixels[highOffset + 1];
          blue += highPixels[highOffset + 2];
          alpha += highPixels[highOffset + 3];
        }
      }
      const offset = (y * size + x) * 4;
      // Colour is weighted by coverage so antialiased edges carry no dark fringe.
      const covered = alpha / 255 || 1;
      rgba[offset] = Math.round(red / covered);
      rgba[offset + 1] = Math.round(green / covered);
      rgba[offset + 2] = Math.round(blue / covered);
      rgba[offset + 3] = Math.round(alpha / samples);
    }
  }

  return rgba;
}

const pngEntries = iconSizes.map((size) => ({ size, png: encodePng(size, renderIcon(size, { small: SMALL_SIZES.has(size) })) }));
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
// The 16 px slot (icon_16x16) takes the pixel-snapped small variant on the full canvas: an 824/1024 inset would leave
// a 13 px tile and put the stem off the pixel grid. Every other size keeps the inset master.
function renderMacIcon(size) {
  if (size === 16) return renderIcon(16, { small: true });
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
// Mobile / PWA outputs: same drawing, shape left to the OS where possible. The adaptive foreground is its own master:
// the mark inside the 66% safe zone of the 108dp layer.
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
