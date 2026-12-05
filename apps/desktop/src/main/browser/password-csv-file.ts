// The guards around a password export on disk. The file is whatever the person saved or dropped, so a
// path is never trusted: it must be a regular file (no link, junction or device), no larger than the
// cap, and start with a known export header. Reading goes through one open handle that is checked
// against what was inspected, and deleting re-checks the file's identity right before the unlink.
import { type BigIntStats, constants } from 'node:fs';
import { lstat, open, unlink } from 'node:fs/promises';
import { basename } from 'node:path';
import { CSV_MAX_BYTES, type PasswordCsvFormat, sniffPasswordCsvFormat } from './password-csv';

/** Enough for any header row the formats use (a 32-column cap on 16K-character fields cannot fit; real headers are tiny). */
export const CSV_HEAD_BYTES = 64 * 1024;

/** A refusal whose text is safe to show: it names no path. */
export class PasswordCsvFileError extends Error {}

export interface PasswordCsvFileInfo {
  path: string;
  name: string;
  dev: bigint;
  ino: bigint;
  size: number;
  mtimeMs: number;
  format: PasswordCsvFormat;
}

export interface InspectOptions {
  /** A file written or created before this time (ms since the epoch) is not the export just made. */
  notBefore?: number;
}

/** File times come from the kernel's coarse clock (a timer tick, up to 10 ms behind Date.now() on Linux) and some
 *  filesystems round them down further. A file written right after the flow started can therefore carry a time a few
 *  ms before the start; this much is tolerated so it is not mistaken for an older file. */
export const FILE_TIME_SLACK_MS = 50;

/** True when the file's times show it existed before `notBefore`. A birth time of 0 means the filesystem or kernel
 *  does not report one (older Linux, some container filesystems), so only the modification time decides then. */
export function predatesFlow(mtimeMs: number, birthtimeMs: number, notBefore: number): boolean {
  const floor = notBefore - FILE_TIME_SLACK_MS;
  return mtimeMs < floor || (birthtimeMs > 0 && birthtimeMs < floor);
}

const READ_ONLY_NO_FOLLOW = constants.O_RDONLY | (constants.O_NOFOLLOW ?? 0);

const sameFile = (a: BigIntStats, b: { dev: bigint; ino: bigint }): boolean => a.dev === b.dev && a.ino === b.ino;

async function lstatRegularFile(path: string): Promise<BigIntStats> {
  let stats: BigIntStats;
  try {
    stats = await lstat(path, { bigint: true });
  } catch {
    throw new PasswordCsvFileError('The file could not be found.');
  }
  // A symlink, junction, device, pipe or directory all fail here, before anything opens the path.
  if (!stats.isFile()) throw new PasswordCsvFileError('Choose a regular file, not a link or folder.');
  return stats;
}

/** Inspects `path` and returns what it is; throws PasswordCsvFileError when it must not be imported. */
export async function inspectPasswordCsvFile(path: string, options: InspectOptions = {}): Promise<PasswordCsvFileInfo> {
  const listed = await lstatRegularFile(path);
  let handle: Awaited<ReturnType<typeof open>>;
  try {
    handle = await open(path, READ_ONLY_NO_FOLLOW);
  } catch {
    throw new PasswordCsvFileError('The file could not be opened.');
  }
  try {
    const opened = await handle.stat({ bigint: true });
    if (!opened.isFile() || !sameFile(opened, listed))
      throw new PasswordCsvFileError('The file changed while it was checked.');
    if (opened.size > BigInt(CSV_MAX_BYTES))
      throw new PasswordCsvFileError('The file is too large to be a password export.');
    const mtimeMs = Number(opened.mtimeMs);
    const birthtimeMs = Number(opened.birthtimeMs);
    if (options.notBefore !== undefined && predatesFlow(mtimeMs, birthtimeMs, options.notBefore))
      throw new PasswordCsvFileError('The file is older than this import.');
    const head = Buffer.alloc(Math.min(CSV_HEAD_BYTES, Number(opened.size)));
    const { bytesRead } = await handle.read(head, 0, head.length, 0);
    const format = sniffPasswordCsvFormat(head.subarray(0, bytesRead));
    if (!format) {
      throw new PasswordCsvFileError(
        'This file is not a password export EasyHub reads. Use a Chrome, Edge, Brave, Firefox, Bitwarden, 1Password or LastPass export.'
      );
    }
    return { path, name: basename(path), dev: opened.dev, ino: opened.ino, size: Number(opened.size), mtimeMs, format };
  } finally {
    await handle.close();
  }
}

/** The file's bytes, read through one handle that must still be the inspected file, never past the cap. The
 *  caller zero-fills the result. */
export async function readPasswordCsvFile(info: PasswordCsvFileInfo): Promise<Buffer> {
  await lstatRegularFile(info.path);
  let handle: Awaited<ReturnType<typeof open>>;
  try {
    handle = await open(info.path, READ_ONLY_NO_FOLLOW);
  } catch {
    throw new PasswordCsvFileError('The file could not be opened.');
  }
  try {
    const opened = await handle.stat({ bigint: true });
    if (!opened.isFile() || !sameFile(opened, info))
      throw new PasswordCsvFileError('The file changed after it was checked.');
    if (opened.size > BigInt(CSV_MAX_BYTES))
      throw new PasswordCsvFileError('The file is too large to be a password export.');
    // One byte past the cap tells a file that grew from one that fits.
    const buffer = Buffer.alloc(CSV_MAX_BYTES + 1);
    let length = 0;
    while (length < buffer.length) {
      const { bytesRead } = await handle.read(buffer, length, buffer.length - length, length);
      if (bytesRead === 0) break;
      length += bytesRead;
    }
    if (length > CSV_MAX_BYTES) {
      buffer.fill(0, 0, length);
      throw new PasswordCsvFileError('The file is too large to be a password export.');
    }
    return buffer.subarray(0, length);
  } finally {
    await handle.close();
  }
}

/** Deletes the file only while it is still the one that was read: same identity (device and inode), size and
 *  modification time. A filesystem that reports no inode (0) cannot prove identity, so the file is kept. False means
 *  it was left alone. */
export async function deletePasswordCsvFile(info: PasswordCsvFileInfo): Promise<boolean> {
  try {
    if (info.ino === 0n) return false;
    const current = await lstat(info.path, { bigint: true });
    const unchanged =
      current.isFile() &&
      sameFile(current, info) &&
      Number(current.size) === info.size &&
      Number(current.mtimeMs) === info.mtimeMs;
    if (!unchanged) return false;
    await unlink(info.path);
    return true;
  } catch {
    return false;
  }
}

const WINDOWS_DEVICE_NAME = /^(con|prn|aux|nul|com[0-9¹²³]|lpt[0-9¹²³])$/i;

/** A Windows path that is not a plain local drive path: a UNC share, a `\\?\` or `\\.\` path (which can name a device)
 *  or a reserved device name. A dropped file is checked with this before anything touches the path. */
export function isUnsafeWindowsPath(path: string): boolean {
  if (!/^[a-zA-Z]:[\\/]/.test(path)) return true;
  const name = basename(path.replaceAll('\\', '/')).split('.')[0].trim();
  return WINDOWS_DEVICE_NAME.test(name) || path.includes(':', 2);
}
