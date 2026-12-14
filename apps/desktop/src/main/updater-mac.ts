import { createHash, timingSafeEqual } from 'node:crypto';
import { createReadStream } from 'node:fs';

export type MacUpdaterArch = 'arm64' | 'x64';

// WHY: Bounds `latest-mac.yml` parsing against oversized/malicious feed responses.
export const MAX_LATEST_MAC_YML_BYTES = 64 * 1024;
// WHY: Caps `files:` entries in a single macOS release manifest.
export const MAX_LATEST_MAC_YML_FILES = 32;
// WHY: SHA-512 digest is always 64 raw bytes (512 bits).
const SHA512_DIGEST_BYTES = 64;

const EASYHUB_RELEASES_BASE = 'https://github.com/AquilaXk/easyhub/releases';
const SAFE_VERSION_RE = /^\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?$/;
const BASE64_RE = /^[A-Za-z0-9+/]+={0,2}$/;

export interface MacManifestFile {
  readonly url: string;
  readonly sha512: string;
  readonly size?: number;
}

export interface LatestMacManifest {
  readonly version: string;
  readonly path?: string;
  readonly sha512?: string;
  readonly files: readonly MacManifestFile[];
}

export interface MacUpdateInfoLike {
  readonly version?: string;
  readonly path?: string;
  readonly sha512?: string;
  readonly files?: ReadonlyArray<{
    readonly url?: string;
    readonly sha512?: string;
    readonly size?: number;
  }>;
}

export interface VerifiedMacArtifact {
  readonly arch: MacUpdaterArch;
  readonly url: string;
  readonly sha512: string;
}

/** Pins Apple Silicon Macs (including Intel builds running under Rosetta 2 via
 *  `app.runningUnderARM64Translation`) to `arm64`, returning `null` off macOS. */
export function resolveMacUpdaterArch(options: {
  platform?: NodeJS.Platform;
  arch?: string;
  runningUnderARM64Translation?: boolean;
}): MacUpdaterArch | null {
  const platform = options.platform ?? process.platform;
  if (platform !== 'darwin') return null;
  if (options.arch === 'arm64' || options.runningUnderARM64Translation === true) {
    return 'arm64';
  }
  return 'x64';
}

/** Validates that `value` is a base64-encoded 512-bit (64-byte) SHA-512 digest. */
export function isValidSha512Base64(value: unknown): value is string {
  if (typeof value !== 'string') return false;
  const trimmed = value.trim();
  if (!trimmed || trimmed.length % 4 !== 0 || !BASE64_RE.test(trimmed)) return false;
  try {
    return Buffer.from(trimmed, 'base64').length === SHA512_DIGEST_BYTES;
  } catch {
    return false;
  }
}

function unquoteYamlScalar(raw: string): string {
  const trimmed = raw.trim();
  if (
    (trimmed.startsWith('"') && trimmed.endsWith('"') && trimmed.length >= 2) ||
    (trimmed.startsWith("'") && trimmed.endsWith("'") && trimmed.length >= 2)
  ) {
    return trimmed.slice(1, -1);
  }
  return trimmed;
}

/** Bounded Fail-Closed parser for electron-builder `latest-mac.yml` manifests. */
export function parseLatestMacYml(yamlText: string): LatestMacManifest {
  if (typeof yamlText !== 'string') {
    throw new Error('latest-mac.yml must be a string.');
  }
  if (Buffer.byteLength(yamlText, 'utf8') > MAX_LATEST_MAC_YML_BYTES) {
    throw new Error('latest-mac.yml exceeds maximum allowed size.');
  }

  let version = '';
  let topPath: string | undefined;
  let topSha512: string | undefined;
  const files: Array<{ url: string; sha512: string; size?: number }> = [];

  let inFiles = false;
  let current: { url: string; sha512: string; size?: number } | null = null;

  const commitCurrent = () => {
    if (!current) return;
    if (files.length >= MAX_LATEST_MAC_YML_FILES) {
      throw new Error('latest-mac.yml exceeds maximum allowed file entries.');
    }
    files.push(current);
    current = null;
  };

  for (const rawLine of yamlText.split(/\r?\n/)) {
    const trimmed = rawLine.trim();
    if (!trimmed || trimmed.startsWith('#')) continue;

    const indent = rawLine.length - rawLine.trimStart().length;
    // Standard YAML allows block sequence items (`- ...`) under `files:` at indent 0.
    if (indent === 0 && !(inFiles && trimmed.startsWith('- '))) {
      commitCurrent();
      inFiles = false;
      const sep = trimmed.indexOf(':');
      if (sep <= 0) continue;
      const key = trimmed.slice(0, sep).trim();
      const val = unquoteYamlScalar(trimmed.slice(sep + 1));
      if (key === 'version') version = val;
      else if (key === 'path') topPath = val;
      else if (key === 'sha512') topSha512 = val;
      else if (key === 'files') inFiles = true;
      continue;
    }

    if (!inFiles) continue;

    if (trimmed.startsWith('- ')) {
      commitCurrent();
      current = { url: '', sha512: '' };
      const rest = trimmed.slice(2).trim();
      const sep = rest.indexOf(':');
      if (sep > 0) {
        const key = rest.slice(0, sep).trim();
        const val = unquoteYamlScalar(rest.slice(sep + 1));
        if (key === 'url') current.url = val;
        else if (key === 'sha512') current.sha512 = val;
        else if (key === 'size') {
          const parsed = Number(val);
          if (Number.isFinite(parsed) && parsed >= 0) current.size = parsed;
        }
      }
      continue;
    }

    if (current) {
      const sep = trimmed.indexOf(':');
      if (sep > 0) {
        const key = trimmed.slice(0, sep).trim();
        const val = unquoteYamlScalar(trimmed.slice(sep + 1));
        if (key === 'url') current.url = val;
        else if (key === 'sha512') current.sha512 = val;
        else if (key === 'size') {
          const parsed = Number(val);
          if (Number.isFinite(parsed) && parsed >= 0) current.size = parsed;
        }
      }
    }
  }
  commitCurrent();

  if (!version) {
    throw new Error('latest-mac.yml is missing a version field.');
  }
  return { version, ...(topPath ? { path: topPath } : {}), ...(topSha512 ? { sha512: topSha512 } : {}), files };
}

function isZipArtifact(url: string): boolean {
  const clean = url.split(/[?#]/, 1)[0].toLowerCase();
  return clean.endsWith('.zip');
}

function archRankForMacUrl(url: string, targetArch: MacUpdaterArch): number {
  const name = url.split(/[?#]/, 1)[0].toLowerCase();
  const isArm64 = /(?:^|[-_.])arm64(?:[-_.]|$)/.test(name);
  const isUniversal = /(?:^|[-_.])universal(?:[-_.]|$)/.test(name);
  const isX64 = /(?:^|[-_.])(?:x64|x86_64|amd64)(?:[-_.]|$)/.test(name);
  if (targetArch === 'arm64') {
    // Match MacUpdater.filterFilesForArch precedence: prefer arm64 over universal; never fall back to x64.
    if (isArm64) return 0;
    if (isUniversal) return 1;
    return -1;
  }
  if (isArm64) return -1;
  if (isX64) return 0;
  if (isUniversal) return 1;
  return 2;
}

/** Verifies that `updateInfo` (or parsed `latest-mac.yml`) contains a `.zip` entry matching
 *  the pinned macOS architecture and carrying a valid 512-bit base64 `sha512` checksum. */
export function verifyMacUpdateInfoForArch(
  updateInfo: MacUpdateInfoLike | LatestMacManifest | undefined,
  targetArch: MacUpdaterArch
): VerifiedMacArtifact {
  if (!updateInfo) {
    throw new Error(`Missing macOS update metadata for ${targetArch}.`);
  }

  const candidates: Array<{ url: string; sha512: string }> = [];
  if (Array.isArray(updateInfo.files) && updateInfo.files.length > 0) {
    for (const entry of updateInfo.files) {
      if (typeof entry?.url === 'string' && entry.url.trim()) {
        candidates.push({ url: entry.url.trim(), sha512: typeof entry.sha512 === 'string' ? entry.sha512.trim() : '' });
      }
    }
  } else if (typeof updateInfo.path === 'string' && updateInfo.path.trim()) {
    candidates.push({
      url: updateInfo.path.trim(),
      sha512: typeof updateInfo.sha512 === 'string' ? updateInfo.sha512.trim() : '',
    });
  }

  const zipCandidates = candidates.filter((entry) => isZipArtifact(entry.url));
  let matched: { url: string; sha512: string } | undefined;
  let bestRank = Number.POSITIVE_INFINITY;
  for (const entry of zipCandidates) {
    const rank = archRankForMacUrl(entry.url, targetArch);
    if (rank >= 0 && rank < bestRank) {
      bestRank = rank;
      matched = entry;
    }
  }
  if (!matched) {
    throw new Error(`No ${targetArch} macOS update archive found in latest-mac.yml.`);
  }
  if (!isValidSha512Base64(matched.sha512)) {
    throw new Error(`Invalid or missing sha512 checksum for ${targetArch} update archive (${matched.url}).`);
  }
  return { arch: targetArch, url: matched.url, sha512: matched.sha512 };
}

/** Streams a downloaded file and compares its SHA-512 digest against `expectedSha512Base64` in constant time. */
export async function verifyFileSha512(filePath: string, expectedSha512Base64: string): Promise<boolean> {
  if (!isValidSha512Base64(expectedSha512Base64)) return false;
  const expected = Buffer.from(expectedSha512Base64.trim(), 'base64');
  const actual = await new Promise<Buffer>((resolve, reject) => {
    const hash = createHash('sha512');
    const stream = createReadStream(filePath);
    stream.on('data', (chunk) => hash.update(chunk));
    stream.once('error', reject);
    stream.once('end', () => resolve(hash.digest()));
  });
  return actual.length === expected.length && timingSafeEqual(actual, expected);
}

/** Returns the verified GitHub Releases URL for manual macOS downloads. */
export function macReleaseDownloadUrl(version?: string): string {
  const clean = typeof version === 'string' ? version.trim().replace(/^v/i, '') : '';
  if (clean && SAFE_VERSION_RE.test(clean)) {
    return `${EASYHUB_RELEASES_BASE}/tag/v${clean}`;
  }
  return `${EASYHUB_RELEASES_BASE}/latest`;
}

/** Restricts external browser opens for manual updates strictly to EasyHub's GitHub Releases over HTTPS. */
export function isAllowedReleaseDownloadUrl(rawUrl: string): boolean {
  try {
    const parsed = new URL(rawUrl);
    return (
      parsed.protocol === 'https:' &&
      parsed.hostname === 'github.com' &&
      !parsed.username &&
      !parsed.password &&
      parsed.pathname.startsWith('/AquilaXk/easyhub/releases/')
    );
  } catch {
    return false;
  }
}
