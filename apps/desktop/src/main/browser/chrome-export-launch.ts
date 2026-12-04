// Opens Chrome on its password export page so the person lands one click from "Export passwords". The
// address and every argument are fixed here: nothing a file, the renderer or the web supplies reaches a
// command line, and no shell is involved. A failed launch is reported so the dialog can show the address to copy.
import { execFile } from 'node:child_process';
import { existsSync } from 'node:fs';
import { join } from 'node:path';

export const CHROME_EXPORT_URL = 'chrome://password-manager/settings';

const REGISTRY_TIMEOUT_MS = 5_000;
const OPEN_TIMEOUT_MS = 10_000;
const APP_PATHS_KEY = 'SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\App Paths\\chrome.exe';
const LINUX_COMMANDS = ['google-chrome', 'google-chrome-stable', 'chromium', 'chromium-browser'];

type ExecFile = typeof execFile;

export interface ChromeLaunchOptions {
  platform?: NodeJS.Platform;
  env?: NodeJS.ProcessEnv;
  execFileImpl?: ExecFile;
  /** Test seam for the standard-location check. */
  exists?: (path: string) => boolean;
}

/** Starts `file` and reports whether it started; the browser keeps running on its own afterwards. */
function startDetached(run: ExecFile, file: string, args: string[]): Promise<boolean> {
  return new Promise((resolve) => {
    const child = run(file, args, { windowsHide: false }, () => undefined);
    child.once('error', () => resolve(false));
    child.once('spawn', () => {
      // Chrome outlives this call: let go of its output pipes so it can neither block on them nor hold the app open.
      child.stdout?.destroy();
      child.stderr?.destroy();
      child.unref();
      resolve(true);
    });
  });
}

function registryChromePath(run: ExecFile, systemRoot: string, hive: 'HKLM' | 'HKCU'): Promise<string | undefined> {
  return new Promise((resolve) => {
    run(
      join(systemRoot, 'System32', 'reg.exe'),
      ['query', `${hive}\\${APP_PATHS_KEY}`, '/ve'],
      { windowsHide: true, timeout: REGISTRY_TIMEOUT_MS, maxBuffer: 16 * 1024 },
      (error, stdout) => {
        const value = error ? undefined : /REG_SZ\s+(.+?)\s*$/m.exec(String(stdout))?.[1];
        resolve(value && /\\chrome\.exe$/i.test(value) ? value : undefined);
      }
    );
  });
}

async function windowsChrome(options: Required<Pick<ChromeLaunchOptions, 'env' | 'exists'>> & { run: ExecFile }) {
  const { env, exists, run } = options;
  const systemRoot = String(env.SystemRoot || 'C:\\Windows');
  const standard = [env.ProgramFiles, env['ProgramFiles(x86)'], env.LOCALAPPDATA]
    .filter((root): root is string => Boolean(root))
    .map((root) => join(root, 'Google', 'Chrome', 'Application', 'chrome.exe'));
  const candidates = [
    await registryChromePath(run, systemRoot, 'HKLM'),
    await registryChromePath(run, systemRoot, 'HKCU'),
    ...standard,
  ];
  return candidates.find((candidate): candidate is string => Boolean(candidate) && exists(candidate as string));
}

/** True when Chrome was started on its export page. */
export async function openChromeExport(options: ChromeLaunchOptions = {}): Promise<boolean> {
  const platform = options.platform ?? process.platform;
  const run = options.execFileImpl ?? execFile;
  if (platform === 'darwin') {
    return await new Promise<boolean>((resolve) => {
      run('/usr/bin/open', ['-a', 'Google Chrome', CHROME_EXPORT_URL], { timeout: OPEN_TIMEOUT_MS }, (error) =>
        resolve(!error)
      );
    });
  }
  if (platform === 'win32') {
    const chrome = await windowsChrome({ env: options.env ?? process.env, exists: options.exists ?? existsSync, run });
    return chrome ? await startDetached(run, chrome, [CHROME_EXPORT_URL]) : false;
  }
  for (const command of LINUX_COMMANDS) {
    if (await startDetached(run, command, [CHROME_EXPORT_URL])) return true;
  }
  return false;
}
