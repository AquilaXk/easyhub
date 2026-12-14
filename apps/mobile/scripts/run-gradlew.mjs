#!/usr/bin/env node
// Cross-platform Gradle wrapper launcher for apps/mobile/android.
// Runs `.\gradlew.bat` via cmd.exe on Windows and `./gradlew` (falling back to
// `sh ./gradlew` when the checkout does not carry +x) on POSIX platforms.
import { spawnSync } from 'node:child_process';
import { accessSync, constants, existsSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

const MOBILE_ROOT = dirname(dirname(fileURLToPath(import.meta.url)));
const DEFAULT_ANDROID_DIR = join(MOBILE_ROOT, 'android');

function isPathExecutable(filePath) {
  try {
    accessSync(filePath, constants.X_OK);
    return true;
  } catch {
    return false;
  }
}

export function resolveGradlewCommand({
  platform = process.platform,
  androidDir = DEFAULT_ANDROID_DIR,
  args = [],
  isExecutable,
  comspec = process.env.ComSpec,
} = {}) {
  if (!Array.isArray(args) || args.length === 0) {
    throw new Error('Usage: node scripts/run-gradlew.mjs <gradle-args...>');
  }
  const cwd = resolve(androidDir);
  if (platform === 'win32') {
    const wrapperPath = join(cwd, 'gradlew.bat');
    return {
      command: comspec?.trim() ? comspec : 'cmd.exe',
      args: ['/d', '/c', '.\\gradlew.bat', ...args],
      cwd,
      wrapperPath,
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
    };
  }
  return {
    command: 'sh',
    args: ['./gradlew', ...args],
    cwd,
    wrapperPath,
  };
}

export function runGradlew(args, options = {}) {
  const spec = resolveGradlewCommand({ ...options, args });
  if (!existsSync(spec.wrapperPath)) {
    throw new Error(`Gradle wrapper not found at ${spec.wrapperPath}`);
  }
  const result = spawnSync(spec.command, spec.args, {
    cwd: spec.cwd,
    stdio: 'inherit',
    env: options.env ?? process.env,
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
