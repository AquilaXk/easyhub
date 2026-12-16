import { deflateSync, inflateSync } from 'node:zlib';
import { existsSync, readFileSync } from 'node:fs';
import { mkdir, writeFile } from 'node:fs/promises';
import { fileURLToPath } from 'node:url';

const iconSizes = [16, 24, 32, 48, 64, 128, 256];
// The EasyHub mark (design/brand): the ribbon logo, a multi-colour gradient raster.
// The masters are PNGs, not SVG paths: the ribbon cannot be drawn as a single
// white path on a dark tile, so the generator resamples the masters instead.
// Nothing here is hand-drawn: change the masters, run this, commit the files.
const GRID = 1024;
// The adaptive-icon foreground layer keeps the ribbon inside the 66% safe zone
// of its canvas (the Android 108dp layer's 66dp safe zone).
const SAFE_ZONE = 0.66;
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

/** Decode a non-interlaced 8-bit PNG (colour types 2 and 6) to RGBA. */
function decodePng(file) {
  const bytes = readFileSync(new URL(file, brandDir));
  if (!bytes.subarray(0, 8).equals(Buffer.from('89504e470d0a1a0a', 'hex'))) throw new Error(`${file} is not a PNG`);
  let cursor = 8;
  let width = 0;
  let height = 0;
  let bitDepth = 0;
  let colourType = 0;
  let interlace = 0;
  const idat = [];
  while (cursor < bytes.length) {
    const length = bytes.readUInt32BE(cursor);
    const type = bytes.toString('ascii', cursor + 4, cursor + 8);
    const body = bytes.subarray(cursor + 8, cursor + 8 + length);
    if (type === 'IHDR') {
      width = body.readUInt32BE(0);
      height = body.readUInt32BE(4);
      bitDepth = body[8];
      colourType = body[9];
      interlace = body[12];
    } else if (type === 'IDAT') {
      idat.push(body);
    } else if (type === 'IEND') {
      break;
    }
    cursor += 12 + length;
  }
  if (bitDepth !== 8 || (colourType !== 2 && colourType !== 6) || interlace !== 0) {
    throw new Error(`${file} must be a non-interlaced 8-bit RGB/RGBA PNG`);
  }
  const channels = colourType === 6 ? 4 : 3;
  const stride = width * channels;
  const raw = inflateSync(Buffer.concat(idat));
  if (raw.length !== (stride + 1) * height) throw new Error(`${file} has unexpected pixel data`);
  const rgba = Buffer.alloc(width * height * 4);
  let previous = Buffer.alloc(stride);
  for (let y = 0; y < height; y += 1) {
    const filter = raw[y * (stride + 1)];
    const row = raw.subarray(y * (stride + 1) + 1, (y + 1) * (stride + 1));
    const out = Buffer.alloc(stride);
    for (let x = 0; x < stride; x += 1) {
      const left = x >= channels ? out[x - channels] : 0;
      const up = previous[x];
      const upLeft = x >= channels ? previous[x - channels] : 0;
      let value = row[x];
      if (filter === 1) value += left;
      else if (filter === 2) value += up;
      else if (filter === 3) value += (left + up) >> 1;
      else if (filter === 4) {
        const p = left + up - upLeft;
        const pa = Math.abs(p - left);
        const pb = Math.abs(p - up);
        const pc = Math.abs(p - upLeft);
        value += pa <= pb && pa <= pc ? left : pb <= pc ? up : upLeft;
      } else if (filter !== 0) {
        throw new Error(`${file} uses unsupported PNG filter ${filter}`);
      }
      out[x] = value & 0xff;
    }
    for (let x = 0; x < width; x += 1) {
      const offset = (y * width + x) * 4;
      rgba[offset] = out[x * channels];
      rgba[offset + 1] = out[x * channels + 1];
      rgba[offset + 2] = out[x * channels + 2];
      rgba[offset + 3] = channels === 4 ? out[x * channels + 3] : 255;
    }
    previous = out;
  }
  return { width, height, rgba };
}

const masters = new Map();
/** A master as RGBA, read once. Every master is a 1024x1024 render of the ribbon. */
function master(file) {
  if (!masters.has(file)) {
    const image = decodePng(file);
    if (image.width !== GRID || image.height !== GRID) throw new Error(`${file} must be ${GRID}x${GRID}`);
    masters.set(file, image);
  }
  return masters.get(file);
}

/** The bounding box of the ribbon's opaque pixels, for fitting it to a safe zone. */
function ribbonBounds() {
  const { rgba } = master('easyhub-ribbon-1024.png');
  let minX = GRID;
  let maxX = -1;
  let minY = GRID;
  let maxY = -1;
  for (let y = 0; y < GRID; y += 1) {
    for (let x = 0; x < GRID; x += 1) {
      if (rgba[(y * GRID + x) * 4 + 3] > 10) {
        if (x < minX) minX = x;
        if (x > maxX) maxX = x;
        if (y < minY) minY = y;
        if (y > maxY) maxY = y;
      }
    }
  }
  if (maxX < minX) throw new Error('easyhub-ribbon-1024.png has no opaque pixels');
  return { minX, maxX, minY, maxY };
}

// Area-average resampling with premultiplied alpha, so the light RGB stored in
// the tile master's fully transparent corners never bleeds into the edge pixels.
const resampled = new Map();
function resample(file, size) {
  const key = `${file}:${size}`;
  if (resampled.has(key)) return resampled.get(key);
  const { rgba } = master(file);
  if (size === GRID) {
    const copy = Buffer.from(rgba);
    resampled.set(key, copy);
    return copy;
  }
  const out = Buffer.alloc(size * size * 4);
  const scale = GRID / size;
  for (let y = 0; y < size; y += 1) {
    const y0 = y * scale;
    const y1 = (y + 1) * scale;
    const sy0 = Math.floor(y0);
    const sy1 = Math.min(GRID, Math.ceil(y1));
    for (let x = 0; x < size; x += 1) {
      const x0 = x * scale;
      const x1 = (x + 1) * scale;
      const sx0 = Math.floor(x0);
      const sx1 = Math.min(GRID, Math.ceil(x1));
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
          const offset = (sy * GRID + sx) * 4;
          const a = rgba[offset + 3] / 255;
          red += rgba[offset] * a * w;
          green += rgba[offset + 1] * a * w;
          blue += rgba[offset + 2] * a * w;
          alpha += a * w;
          weight += w;
        }
      }
      const offset = (y * size + x) * 4;
      const covered = alpha / weight;
      out[offset] = covered > 0 ? Math.round(red / alpha) : 0;
      out[offset + 1] = covered > 0 ? Math.round(green / alpha) : 0;
      out[offset + 2] = covered > 0 ? Math.round(blue / alpha) : 0;
      out[offset + 3] = Math.round((alpha / weight) * 255);
    }
  }
  resampled.set(key, out);
  return out;
}

// shape: 'rounded' / 'rounded-flat' (the tile master with its rounded corners),
// 'circle' / 'full' (the OS masks mobile icons; the full-bleed master fills the
// canvas), or 'none' (the adaptive-icon foreground layer: the ribbon alone on a
// transparent canvas, fitted to the safe zone).
function renderIcon(size, { shape = 'rounded' } = {}) {
  if (shape === 'none') {
    const bounds = ribbonBounds();
    const ribbonWidth = bounds.maxX - bounds.minX + 1;
    const fit = Math.max(1, Math.round((size * SAFE_ZONE * GRID) / ribbonWidth));
    const small = resample('easyhub-ribbon-1024.png', fit);
    const rgba = Buffer.alloc(size * size * 4);
    const offsetX = Math.floor((size - fit) / 2);
    const offsetY = Math.floor((size - fit) / 2);
    for (let y = 0; y < fit; y += 1) {
      small.copy(rgba, ((y + offsetY) * size + offsetX) * 4, y * fit * 4, (y + 1) * fit * 4);
    }
    return rgba;
  }
  if (shape === 'circle') {
    const rgba = resample('easyhub-ribbon-fullbleed-1024.png', size);
    const out = Buffer.from(rgba);
    for (let y = 0; y < size; y += 1) {
      for (let x = 0; x < size; x += 1) {
        if (Math.hypot(x + 0.5 - size / 2, y + 0.5 - size / 2) > size / 2) {
          const offset = (y * size + x) * 4;
          out[offset] = 0;
          out[offset + 1] = 0;
          out[offset + 2] = 0;
          out[offset + 3] = 0;
        }
      }
    }
    return out;
  }
  if (shape === 'full') return resample('easyhub-ribbon-fullbleed-1024.png', size);
  return resample('easyhub-ribbon-tile-1024.png', size);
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
    encodePng(foregroundSize, renderIcon(foregroundSize, { shape: 'none' })),
  );
}
if (hasMobile) {
  await writeFile(
    `${mobileRoot}ios/App/App/Assets.xcassets/AppIcon.appiconset/AppIcon-512@2x.png`,
    encodePng(1024, renderIcon(1024, { shape: 'full' }), true),
  );
}
await writeFile(`${publicDir}easyhub-192.png`, encodePng(192, renderIcon(192, { shape: 'full' }), true));
await writeFile(`${publicDir}easyhub-512.png`, encodePng(512, renderIcon(512, { shape: 'full' }), true));
console.log(`BRAND_ICONS=EasyHub; ICO_BYTES=${offset}; ICNS_BYTES=${icnsBody.length + 8}`);
