#!/usr/bin/env node
// Cross-platform Gradle wrapper launcher for apps/mobile/android.
// Runs `.\gradlew.bat` via `cmd.exe /d /s /c` with explicit argument quoting on
// Windows, and `./gradlew` (falling back to `sh ./gradlew` when the checkout
// does not carry +x) on POSIX platforms.
import { spawnSync } from 'node:child_process';
import { accessSync, constants, statSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

const MOBILE_ROOT = dirname(dirname(fileURLToPath(import.meta.url)));
const DEFAULT_ANDROID_DIR = join(MOBILE_ROOT, 'android');

const UNSAFE_WINDOWS_BAT_ARG = /[\0\r\n"%!]/;
const NEEDS_WINDOWS_QUOTING = /[\s&|<>()^;,=]/;

function isPathExecutable(filePath) {
  try {
    accessSync(filePath, constants.X_OK);
    return true;
  } catch {
    return false;
  }
}

function isRegularFile(filePath) {
  return statSync(filePath, { throwIfNoEntry: false })?.isFile() === true;
}

export function quoteWindowsBatArg(arg) {
  if (typeof arg !== 'string') {
    throw new Error('Gradle arguments must be strings');
  }
  if (UNSAFE_WINDOWS_BAT_ARG.test(arg)) {
    throw new Error(`Unsafe character for Windows cmd.exe batch invocation in Gradle argument: ${JSON.stringify(arg)}`);
  }
  if (arg.length === 0) {
    return '""';
  }
  if (NEEDS_WINDOWS_QUOTING.test(arg)) {
    return `"${arg}"`;
  }
  return arg;
}

export function resolveGradlewCommand({
  platform = process.platform,
  androidDir = DEFAULT_ANDROID_DIR,
  args = [],
  isExecutable,
  comspec,
  env = process.env,
} = {}) {
  if (!Array.isArray(args) || args.length === 0) {
    throw new Error('Usage: node scripts/run-gradlew.mjs <gradle-args...>');
  }
  const cwd = resolve(androidDir);
  if (platform === 'win32') {
    const wrapperPath = join(cwd, 'gradlew.bat');
    const resolvedComspec = comspec ?? env?.ComSpec ?? env?.COMSPEC;
    const commandLine = ['.\\gradlew.bat', ...args.map(quoteWindowsBatArg)].join(' ');
    return {
      command: resolvedComspec?.trim() ? resolvedComspec.trim() : 'cmd.exe',
      args: ['/d', '/s', '/c', `"${commandLine}"`],
      cwd,
      wrapperPath,
      spawnOptions: { windowsVerbatimArguments: true },
    };
  }
  const wrapperPath = join(cwd, 'gradlew');
  const executable = typeof isExecutable === 'boolean' ? isExecutable : isPathExecutable(wrapperPath);
  if (executable) {
    return {
      command: './gradlew',
      args: [...args],
      cwd,
      wrapperPath,
      spawnOptions: {},
    };
  }
  return {
    command: 'sh',
    args: ['./gradlew', ...args],
    cwd,
    wrapperPath,
    spawnOptions: {},
  };
}

export function runGradlew(args, options = {}) {
  const spec = resolveGradlewCommand({ ...options, args });
  if (!isRegularFile(spec.wrapperPath)) {
    throw new Error(`Gradle wrapper not found at ${spec.wrapperPath}`);
  }
  const spawnFn = options.spawnSync ?? spawnSync;
  const result = spawnFn(spec.command, spec.args, {
    cwd: spec.cwd,
    stdio: 'inherit',
    env: options.env ?? process.env,
    ...spec.spawnOptions,
  });
  if (result.error) {
    throw new Error(`Failed to launch ${spec.command}: ${result.error.message}`);
  }
  if (result.signal) {
    throw new Error(`Gradle wrapper terminated by signal ${result.signal}`);
  }
  return result.status ?? 1;
}

const invokedPath = process.argv[1] ? pathToFileURL(resolve(process.argv[1])).href : '';
if (invokedPath === import.meta.url) {
  try {
    process.exitCode = runGradlew(process.argv.slice(2));
  } catch (error) {
    process.stderr.write(`[mobile:gradlew] ${error?.message || error}\n`);
    process.exitCode = 1;
  }
}
