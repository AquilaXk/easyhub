// The launch recipe of the functional tests: a temporary profile that holds every store the app writes, a core staged
// into it, and the Electron executable and arguments for the chosen mode. Owned logic is reused, not copied:
// createIsolatedDevEnv (env stripping and store paths), seedReadyConfig (onboarding done) and stageInstanceCore (core
// copy with its js-runtime.json) are the same ones `dev:isolated` runs.

import { rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { fileURLToPath } from 'node:url';

import { resolveDevCoreBinary, seedReadyConfig, stageInstanceCore } from '../dev-isolated/build-core.mjs';
import { createIsolatedDevEnv } from '../dev-profile.mjs';
import { electronBinary } from '../electron-binary.mjs';

export const desktopDir = fileURLToPath(new URL('../..', import.meta.url));

/** The e2e variable names a run reads; everything else the process inherits is stripped by createIsolatedDevEnv. */
export const E2E_ENV = Object.freeze({ mode: 'E2E_MODE', executable: 'E2E_EXECUTABLE', core: 'E2E_CORE_BIN' });

/** The core binary a run stages: the named one, else the dev build of this checkout. Throws when there is none. */
export function resolveCore(env = process.env) {
  const named = env[E2E_ENV.core];
  const binary = named || resolveDevCoreBinary(env, { gatePath: null, targetDir: null, checkFreshness: false });
  if (!binary) throw new Error(`no core binary: set ${E2E_ENV.core} or build native/core (debug) first`);
  return binary;
}

/**
 * A fresh profile. `relay` is off unless a test passes a loopback relay; `core` is only staged for the unpackaged mode,
 * because a packaged app starts the core it ships. Returns the env to launch with and a `dispose()` that removes the
 * profile directory (after the app has exited).
 */
export async function createE2eProfile({ mode, core, parent = process.env, parentDir = tmpdir(), relay = 'off' }) {
  const env = await createIsolatedDevEnv(parent, parentDir);
  const profile = env.EASYHUB_DESKTOP_USER_DATA;
  await seedReadyConfig(env.EASYHUB_DATA_DIR, { skipOnboarding: true });
  await writeFile(env.EASYHUB_PROJECTS_FILE, '{}\n');
  env.EASYHUB_RELAY_URL = relay;
  // Keep the fixture-built launch environment: the user's login shell PATH and exported secrets must not enter a test.
  env.EASYHUB_DISABLE_LOGIN_SHELL_ENV = '1';
  if (mode === 'unpackaged') {
    const { stagedExe } = await stageInstanceCore({ sourceExe: core, instanceDir: profile });
    env.EASYHUBD_BIN = stagedExe;
  }
  return {
    env,
    profile,
    dispose: () => rm(profile, { recursive: true, force: true, maxRetries: 4, retryDelay: 500 }),
  };
}

/** What `electron.launch` gets. The unpackaged mode runs the checkout's built app with the Electron of node_modules;
 *  the packaged mode runs the named executable alone. */
export function launchSpec({ mode, executable, cwd = desktopDir }) {
  // The mock keychain keeps safeStorage in memory: a test launch must neither pop a macOS keychain dialog nor write
  // the dev key into the machine's login keychain.
  const isolatedKeychain = ['--use-mock-keychain'];
  if (mode === 'unpackaged') return { executablePath: electronBinary(), args: [...isolatedKeychain, '.'], cwd };
  if (mode === 'packaged') {
    if (!executable) throw new Error(`packaged mode needs ${E2E_ENV.executable}`);
    return { executablePath: executable, args: isolatedKeychain, cwd };
  }
  throw new Error(`unknown E2E_MODE: ${mode}`);
}
