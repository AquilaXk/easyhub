import { execFile } from 'node:child_process';
import { promisify } from 'node:util';

const execute = promisify(execFile);

// WHY: Bounds `codesign -dvv` subprocess wait so startup never stalls on a hung security daemon.
const CODESIGN_TIMEOUT_MS = 2_000;
// WHY: Caps `codesign -dvv` output buffer against malformed or unexpectedly verbose metadata.
const CODESIGN_MAX_BUFFER_BYTES = 64 * 1024;
// WHY: Bounds raw signature output scanned by the parser to avoid pathological regex or line scans.
const MAX_CODESIGN_INSPECT_BYTES = 64 * 1024;

export type MacCodeSignatureStatus = 'signed' | 'adhoc' | 'unsigned';

export type MacCodesignRunner = (bundlePath: string) => Promise<{ stdout: string; stderr: string }>;

/** Resolves `/Foo.app/Contents/MacOS/Foo` to `/Foo.app`; leaves other paths unchanged. */
export function resolveMacAppBundlePath(execPath: string): string {
  const normalized = String(execPath || '').trim();
  const marker = '/Contents/MacOS/';
  const index = normalized.indexOf(marker);
  if (index > 0 && normalized.slice(0, index).endsWith('.app')) {
    return normalized.slice(0, index);
  }
  return normalized;
}

/** Parses `codesign -dvv` output into a Fail-Closed signing classification. */
export function inspectMacCodeSignature(rawOutput: string): MacCodeSignatureStatus {
  const output = String(rawOutput ?? '').slice(0, MAX_CODESIGN_INSPECT_BYTES);
  if (!output.trim()) return 'unsigned';

  let adhoc = false;
  let trustedAuthority = false;

  for (const rawLine of output.split(/\r?\n/)) {
    const line = rawLine.trim();
    if (!line) continue;
    if (/^Signature=adhoc$/i.test(line)) {
      adhoc = true;
    } else if (/^Authority=(?:Developer ID Application|Apple Distribution|Apple Development):/i.test(line)) {
      trustedAuthority = true;
    }
  }

  if (adhoc) return 'adhoc';
  if (trustedAuthority) return 'signed';
  return 'unsigned';
}

const defaultCodesignRunner: MacCodesignRunner = (bundlePath) =>
  execute('/usr/bin/codesign', ['-dvv', bundlePath], {
    timeout: CODESIGN_TIMEOUT_MS,
    maxBuffer: CODESIGN_MAX_BUFFER_BYTES,
    encoding: 'utf8',
  });

/** Detects whether the current macOS bundle carries a real Apple/Developer ID code signature.
 *  Non-macOS platforms return `'signed'` so unsigned-macOS fallbacks remain macOS-only. */
export async function detectMacCodeSignature(options: {
  platform?: NodeJS.Platform;
  isPackaged: boolean;
  execPath: string;
  runCodesign?: MacCodesignRunner;
}): Promise<MacCodeSignatureStatus> {
  const platform = options.platform ?? process.platform;
  if (platform !== 'darwin') return 'signed';
  if (!options.isPackaged) return 'unsigned';

  const bundlePath = resolveMacAppBundlePath(options.execPath);
  if (!bundlePath) return 'unsigned';

  const runner = options.runCodesign ?? defaultCodesignRunner;
  try {
    const { stdout, stderr } = await runner(bundlePath);
    // `codesign -dvv` writes signing fields to stderr; inspect both streams defensively.
    return inspectMacCodeSignature(`${stderr ?? ''}\n${stdout ?? ''}`);
  } catch {
    // Fail closed: any execution error, timeout, or unsigned exit code treats the build as unsigned.
    return 'unsigned';
  }
}

let cachedStatus: MacCodeSignatureStatus | null = null;
let probePromise: Promise<MacCodeSignatureStatus> | null = null;

/** Primes the process-wide signature status once on macOS startup. */
export function primeMacCodeSignature(options: {
  platform?: NodeJS.Platform;
  isPackaged: boolean;
  execPath: string;
  runCodesign?: MacCodesignRunner;
}): Promise<MacCodeSignatureStatus> {
  if (cachedStatus !== null) return Promise.resolve(cachedStatus);
  probePromise ??= detectMacCodeSignature(options).then((status) => {
    cachedStatus = status;
    return status;
  });
  return probePromise;
}

/** Synchronous Fail-Closed check: returns true on macOS until a real signature is confirmed. */
export function isUnsignedMacApp(options: {
  platform?: NodeJS.Platform;
  isPackaged: boolean;
}): boolean {
  const platform = options.platform ?? process.platform;
  if (platform !== 'darwin') return false;
  if (!options.isPackaged) return true;
  return cachedStatus !== 'signed';
}

export function getMacCodeSignatureStatus(): MacCodeSignatureStatus | null {
  return cachedStatus;
}

export function resetMacCodeSignatureCacheForTest(): void {
  cachedStatus = null;
  probePromise = null;
}
