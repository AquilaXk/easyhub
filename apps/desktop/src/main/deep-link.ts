import { execFile } from 'node:child_process';
import { mkdir, readFile, writeFile } from 'node:fs/promises';
import { homedir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { promisify } from 'node:util';

const execFileAsync = promisify(execFile);

export const DEEP_LINK_SCHEME = 'easyhub';
export const MAX_DEEP_LINK_URL_LENGTH = 2_048;
export const MAX_SESSION_ID_LENGTH = 128;

// Safe session identifiers: start with alphanumeric, followed by bounded safe characters, no path traversal.
const SAFE_SESSION_ID_PATTERN = /^[A-Za-z0-9][A-Za-z0-9._:-]{0,127}$/;
// ASCII control characters (0x00-0x1F, 0x7F) are rejected before URL parsing because WHATWG URL strips tabs/newlines.
// biome-ignore lint/suspicious/noControlCharactersInRegex: intentional fail-closed rejection of raw ASCII control bytes
const CONTROL_CHAR_PATTERN = /[\u0000-\u001f\u007f]/;
const DECIMAL_PORT_PATTERN = /^\d+$/;
const LINUX_DESKTOP_ENTRY_FILENAME = 'easyhub-url-handler.desktop';

export interface DeepLinkSessionTarget {
  readonly kind: 'session';
  readonly sessionId: string;
  readonly url: string;
}

export type DeepLinkTarget = DeepLinkSessionTarget;

export interface ParsedLaunchArgs {
  /** Flags parsed strictly BEFORE `--`. Flags after `--` are never interpreted. */
  readonly flags: Readonly<Record<string, string | boolean>>;
  /** Validated remote debugging port parsed ONLY from flags before `--`. */
  readonly remoteDebuggingPort: number | null;
  /** All positional arguments (including everything after `--`). */
  readonly positionalArgs: readonly string[];
  /** All validated `easyhub://` deep links found in positional arguments. */
  readonly deepLinks: readonly DeepLinkTarget[];
  /** First validated deep link, if any. */
  readonly deepLink: DeepLinkTarget | null;
  /** True when `--` separator was present in argv. */
  readonly hadSeparator: boolean;
}

export function isValidDeepLinkSessionId(candidate: string): boolean {
  if (candidate.length === 0 || candidate.length > MAX_SESSION_ID_LENGTH) return false;
  if (CONTROL_CHAR_PATTERN.test(candidate)) return false;
  if (candidate.includes('..')) return false;
  return SAFE_SESSION_ID_PATTERN.test(candidate);
}

/**
 * Parses and validates an `easyhub://session/<id>` deep link.
 * Rejects control characters, path traversal, credentials, ports, extra path segments, and oversized inputs.
 */
export function parseDeepLinkUrl(rawUrl: string): DeepLinkTarget | null {
  if (typeof rawUrl !== 'string') return null;
  if (rawUrl.length === 0 || rawUrl.length > MAX_DEEP_LINK_URL_LENGTH) return null;
  if (CONTROL_CHAR_PATTERN.test(rawUrl)) return null;

  let parsed: URL;
  try {
    parsed = new URL(rawUrl);
  } catch {
    return null;
  }

  if (parsed.protocol !== `${DEEP_LINK_SCHEME}:`) return null;
  if (parsed.username || parsed.password || parsed.port) return null;
  if (parsed.hostname.toLowerCase() !== 'session') return null;

  // Reject raw path traversal / encoded separators before decoding.
  const rawPath = parsed.pathname;
  if (!rawPath.startsWith('/') || rawPath.length < 2) return null;
  const rawSegment = rawPath.slice(1);
  if (rawSegment.includes('/') || rawSegment.includes('\\')) return null;

  let sessionId: string;
  try {
    sessionId = decodeURIComponent(rawSegment);
  } catch {
    return null;
  }

  if (!isValidDeepLinkSessionId(sessionId)) return null;
  return {
    kind: 'session',
    sessionId,
    url: `${DEEP_LINK_SCHEME}://session/${sessionId}`,
  };
}

function parsePortValue(value: string): number | null {
  if (!DECIMAL_PORT_PATTERN.test(value)) return null;
  const port = Number(value);
  if (!Number.isInteger(port) || port < 1 || port > 65535) return null;
  return port;
}

function parseFlagToken(
  arg: string,
  nextArg: string | undefined,
  flags: Record<string, string | boolean>
): { consumedNext: boolean; remoteDebuggingPort: number | null } {
  const body = arg.slice(2);
  if (!body) return { consumedNext: false, remoteDebuggingPort: null };

  const eqIndex = body.indexOf('=');
  if (eqIndex > 0) {
    const name = body.slice(0, eqIndex);
    const value = body.slice(eqIndex + 1);
    flags[name] = value;
    return {
      consumedNext: false,
      remoteDebuggingPort: name === 'remote-debugging-port' ? parsePortValue(value) : null,
    };
  }

  if (body === 'remote-debugging-port' && nextArg !== undefined && nextArg !== '--' && !nextArg.startsWith('-')) {
    const port = parsePortValue(nextArg);
    flags[body] = nextArg;
    return { consumedNext: true, remoteDebuggingPort: port };
  }

  flags[body] = true;
  return { consumedNext: false, remoteDebuggingPort: null };
}

/**
 * Strictly parses launch arguments so Electron/app flags are ONLY interpreted before `--`.
 * Anything after `--` is treated exclusively as positional data (extracting valid `easyhub://` URLs
 * without ever interpreting `--remote-debugging-port`, `--inspect`, or any other flag).
 */
export function parseLaunchArgs(argv: readonly string[]): ParsedLaunchArgs {
  const flags: Record<string, string | boolean> = {};
  const positionalArgs: string[] = [];
  const deepLinks: DeepLinkTarget[] = [];
  let remoteDebuggingPort: number | null = null;
  let hadSeparator = false;

  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (typeof arg !== 'string') continue;

    if (!hadSeparator && arg === '--') {
      hadSeparator = true;
      continue;
    }

    if (!hadSeparator && arg.startsWith('--')) {
      const parsed = parseFlagToken(arg, argv[i + 1], flags);
      if (parsed.remoteDebuggingPort !== null) {
        remoteDebuggingPort = parsed.remoteDebuggingPort;
      }
      if (parsed.consumedNext) i += 1;
      continue;
    }

    positionalArgs.push(arg);
    const target = parseDeepLinkUrl(arg);
    if (target) deepLinks.push(target);
  }

  return {
    flags,
    remoteDebuggingPort,
    positionalArgs,
    deepLinks,
    deepLink: deepLinks[0] ?? null,
    hadSeparator,
  };
}

export interface ProtocolClientApp {
  setAsDefaultProtocolClient(protocol: string, path?: string, args?: string[]): boolean;
}

export interface RegisterProtocolClientOptions {
  readonly defaultApp?: boolean;
  readonly execPath?: string;
  readonly argv?: readonly string[];
  readonly platform?: NodeJS.Platform;
}

/**
 * Registers the `easyhub://` protocol client cleanly, inserting `--` before the URL on Windows
 * and unpackaged dev launches so deep-link URLs never appear in the flag section.
 */
export function registerDeepLinkProtocolClient(
  appLike: ProtocolClientApp,
  options: RegisterProtocolClientOptions = {}
): boolean {
  const defaultApp = options.defaultApp ?? Boolean(process.defaultApp);
  const execPath = options.execPath ?? process.execPath;
  const argv = options.argv ?? process.argv;
  const platform = options.platform ?? process.platform;

  try {
    if (defaultApp && argv.length >= 2 && argv[1]) {
      return appLike.setAsDefaultProtocolClient(DEEP_LINK_SCHEME, execPath, [resolve(argv[1]), '--']);
    }
    if (platform === 'win32') {
      return appLike.setAsDefaultProtocolClient(DEEP_LINK_SCHEME, execPath, ['--']);
    }
    return appLike.setAsDefaultProtocolClient(DEEP_LINK_SCHEME);
  } catch {
    return false;
  }
}

/**
 * Escapes an executable path for use inside a double-quoted FreeDesktop `.desktop` Exec= argument.
 * Escapes `\`, `"`, `$`, `` ` `` per Desktop Entry Spec and doubles `%` so literal percent signs
 * are never expanded as field codes.
 */
export function escapeDesktopExecArg(value: string): string {
  return value.replace(/[\\"$`]/g, (ch) => `\\${ch}`).replace(/%/g, '%%');
}

export function buildLinuxAppImageDesktopEntry(appImagePath: string): string {
  const quotedExec = `"${escapeDesktopExecArg(appImagePath)}"`;
  return [
    '[Desktop Entry]',
    'Type=Application',
    'Name=EasyHub',
    'Comment=EasyHub URL Handler',
    `Exec=${quotedExec} -- %u`,
    'Terminal=false',
    'NoDisplay=true',
    `MimeType=x-scheme-handler/${DEEP_LINK_SCHEME};`,
    'Categories=Development;Utility;',
    '',
  ].join('\n');
}

export interface LinuxAppImageRegistrationResult {
  readonly status: 'skipped' | 'written' | 'unchanged' | 'failed';
  readonly path: string | null;
  readonly error?: string;
}

export interface RegisterLinuxAppImageOptions {
  readonly platform?: NodeJS.Platform;
  readonly env?: NodeJS.ProcessEnv;
  readonly homeDir?: string;
  readonly runXdgMime?: (desktopFilename: string, mimeType: string) => Promise<void>;
}

async function defaultRunXdgMime(desktopFilename: string, mimeType: string): Promise<void> {
  try {
    await execFileAsync('xdg-mime', ['default', desktopFilename, mimeType], { timeout: 5_000 });
  } catch {
    // Best-effort: desktop environments without xdg-mime still pick up the .desktop file.
  }
}

/**
 * On Linux AppImage launches, idempotently writes a user-level `.desktop` handler
 * under `~/.local/share/applications/easyhub-url-handler.desktop` with `Exec="..." -- %u`
 * so `easyhub://` links always arrive after `--`. Non-fatal on any error.
 */
export async function registerLinuxAppImageDesktopEntry(
  options: RegisterLinuxAppImageOptions = {}
): Promise<LinuxAppImageRegistrationResult> {
  const platform = options.platform ?? process.platform;
  const env = options.env ?? process.env;
  const appImagePath = env.APPIMAGE?.trim();

  if (platform !== 'linux' || !appImagePath || CONTROL_CHAR_PATTERN.test(appImagePath)) {
    return { status: 'skipped', path: null };
  }

  const xdgDataHome = env.XDG_DATA_HOME?.trim();
  const baseDir = xdgDataHome || join(options.homeDir ?? homedir(), '.local', 'share');
  const entryPath = join(baseDir, 'applications', LINUX_DESKTOP_ENTRY_FILENAME);
  const content = buildLinuxAppImageDesktopEntry(appImagePath);
  const runXdgMime = options.runXdgMime ?? defaultRunXdgMime;

  try {
    let existing: string | null = null;
    try {
      existing = await readFile(entryPath, 'utf8');
    } catch (error) {
      if ((error as NodeJS.ErrnoException)?.code !== 'ENOENT') throw error;
    }

    if (existing === content) {
      return { status: 'unchanged', path: entryPath };
    }

    await mkdir(dirname(entryPath), { recursive: true });
    await writeFile(entryPath, content, { encoding: 'utf8', mode: 0o644 });
    await runXdgMime(LINUX_DESKTOP_ENTRY_FILENAME, `x-scheme-handler/${DEEP_LINK_SCHEME}`).catch(() => undefined);
    return { status: 'written', path: entryPath };
  } catch (error) {
    return {
      status: 'failed',
      path: entryPath,
      error: error instanceof Error ? error.message : String(error),
    };
  }
}
