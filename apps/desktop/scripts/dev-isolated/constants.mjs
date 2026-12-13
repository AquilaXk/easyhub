import { randomBytes } from 'node:crypto';
import { readFileSync } from 'node:fs';
import { readFile, rename, writeFile } from 'node:fs/promises';
import { homedir } from 'node:os';
import { join, relative, resolve, sep } from 'node:path';
import { fileURLToPath } from 'node:url';
import { DEV_DEBUG_PORT, devRendererPortFor } from '../dev-profile.mjs';

export const desktopDir = fileURLToPath(new URL('../..', import.meta.url));
export const repoDir = resolve(desktopDir, '..', '..');
export const supervisorScript = fileURLToPath(new URL('../dev-isolated-supervisor.mjs', import.meta.url));
export const NAME = /^[a-z0-9][a-z0-9-]{0,47}$/i;
export const DEFAULT_TTL_MS = 2 * 60 * 60 * 1000;
export const DEFAULT_START_TIMEOUT_MS = 300_000;
/** Where the runtime defines the idle-agent parking period (`IDLE_RELEASE_MS`). */
export const RUNTIME_IDLE_RELEASE_SOURCE = 'native/core/crates/easyhub-agent/src/agent_tool/idle_release.rs';
const FALLBACK_IDLE_MS = 600_000;

/** Reads the runtime's `IDLE_RELEASE_MS` (the time after which an idle agent is parked and cannot use
 *  the instance without a new turn) directly from the repository source. Throws if missing or renamed. */
export function readRuntimeIdleReleaseMs(repo = repoDir) {
  const sourcePath = join(repo, RUNTIME_IDLE_RELEASE_SOURCE);
  const text = readFileSync(sourcePath, 'utf8');
  const match = /\bpub\s+const\s+IDLE_RELEASE_MS\b[^=]*=\s*([0-9_]+(?:\.[0-9_]+)?)\s*;/.exec(text);
  if (!match) {
    throw new Error(`Could not find pub const IDLE_RELEASE_MS in ${sourcePath}.`);
  }
  const value = Number(match[1].replaceAll('_', ''));
  if (!Number.isFinite(value) || value <= 0) {
    throw new Error(`Invalid IDLE_RELEASE_MS value (${match[1]}) in ${sourcePath}.`);
  }
  return value;
}

// Primary ends are owner-session exit, explicit stop, and replacement on source change.
// Backstop idle period matches the runtime's idle-agent parking period (`IDLE_RELEASE_MS`, 10 min):
// once an owning agent has been parked, it cannot use the instance without a new turn.
// Falls back to 10 min at module load so a rename in Rust never crashes tool imports (caught by unit test).
export const DEFAULT_IDLE_MS = (() => {
  try {
    return readRuntimeIdleReleaseMs();
  } catch {
    return FALLBACK_IDLE_MS;
  }
})();
export const DEFAULT_CAPTURE_NAME = 'capture';
/** The only relay an isolated instance may dial: one on this machine. */
export const LOOPBACK_RELAY = /^ws:\/\/(?:127\.0\.0\.1|localhost):\d{1,5}\/?$/;
export const CDP_PORT_RANGE = Object.freeze([9400, 9899]);
export const RESERVED_PORTS = new Set([DEV_DEBUG_PORT, devRendererPortFor(DEV_DEBUG_PORT)]);

export const HELP_TEXT = `Usage (from apps/desktop):
  npm run dev:isolated -- --name <tag> [--hmr] [--phone-relay] [--reuse] [--copy-auth] [--onboarding]
    [--ttl-minutes=120] [--idle-minutes=${DEFAULT_IDLE_MS / 60_000}] [--require-fresh-core]
    [--owner-pid=<pid|none>] [--foreground]
    [--config-overlay=<json>] [--pass-env=NAME,...] [--inspect-main=<port>]
  npm run dev:isolated:ensure -- [--name <tag>] [--phone-relay] [--hmr] [--copy-auth] [--require-fresh-core]
  npm run dev:isolated:capture -- --out <file-or-dir> [--phone] [--eval <file> ...] [--require-fresh-core]
  npm run dev:isolated:list
  npm run dev:isolated:stop -- --name <tag> | --all [--all-sessions]
  npm run dev:isolated:sweep [-- --all] [--all-sessions]

Build modes:
  default (capture): static unminified dev build served from disk. Runs production React and bundled CSS,
    so it is close to the shipped app but is NOT the live Vite HMR dev build.
  --hmr: runs electron-vite dev for live renderer HMR while editing UI code.

Session isolation & lifecycle:
  Instances belong to the session that started them and are never shared across agents.
  ensure/capture reuse this session's instance only while every file read by the build (main, preload,
    renderer, relay, native modules) and config match; any edit triggers a rebuild.
  Clients connect to CDP through the supervisor: attached clients pause idle shutdown, and disconnect
    starts the backstop idle period (default ${DEFAULT_IDLE_MS / 60_000} min, from IDLE_RELEASE_MS in ${RUNTIME_IDLE_RELEASE_SOURCE}; 0 disables).
  For parked agent sessions, the instance ends when the session ends, on explicit stop, on source change,
    or after the ${DEFAULT_IDLE_MS / 60_000}-minute idle backstop.
  For sessions that are never parked (a Lead session or an interactive terminal), the instance ends on
    explicit dev:isolated:stop, when the terminal/owner process exits (or Ctrl-C with --foreground), on
    replacement after a source change, or after --idle-minutes / --ttl-minutes.
  A dev core binary older than its Rust sources warns by default; pass --require-fresh-core to refuse.
  stop --all stops only this session's instances; pass --all-sessions to stop across all sessions.
`;

/** Every isolated instance lives below this root; nothing else is ever deleted. */
export function isolatedRoot(env = process.env) {
  if (env.EASYHUB_DEV_ISOLATED_ROOT) return resolve(env.EASYHUB_DEV_ISOLATED_ROOT);
  return env.LOCALAPPDATA ? join(env.LOCALAPPDATA, 'easyhub-dev-isolated') : join(homedir(), '.easyhub-dev-isolated');
}

export const leasesDir = (root) => join(root, 'leases');
export const portsDir = (root) => join(root, 'ports');
export const locksDir = (root) => join(root, 'locks');
export const instancesDir = (root) => join(root, 'instances');
export const leasePath = (root, name) => join(leasesDir(root), `${name}.json`);
export const lockPath = (root, name) => join(locksDir(root), `${name}.lock`);

export function assertName(name) {
  if (!NAME.test(name ?? '')) throw new Error('--name must use letters, digits and hyphens (at most 48).');
}

export function isPidAlive(pid) {
  if (!Number.isInteger(pid) || pid <= 0) return false;
  try {
    process.kill(pid, 0);
  } catch (error) {
    if (error.code !== 'EPERM') return false;
  }
  if (process.platform === 'linux') {
    try {
      const stat = readFileSync(`/proc/${pid}/stat`, 'utf8');
      const rparen = stat.lastIndexOf(')');
      const state = rparen >= 0 ? stat.slice(rparen + 1).trim()[0] : null;
      if (state === 'Z' || state === 'X' || state === 'x') return false;
    } catch (error) {
      if (error?.code === 'ENOENT' || error?.code === 'ESRCH') return false;
    }
  }
  return true;
}

export async function readJson(path) {
  try {
    return JSON.parse(await readFile(path, 'utf8'));
  } catch (error) {
    if (error.code === 'ENOENT') return null;
    throw error;
  }
}

export async function replaceJson(path, value) {
  const temporary = `${path}.${process.pid}.${randomBytes(4).toString('hex')}.tmp`;
  await writeFile(temporary, JSON.stringify(value, null, 2));
  await rename(temporary, path);
}

export const insideDir = (path, parent) => {
  const rel = relative(resolve(parent), resolve(path));
  return rel === '' || (!rel.startsWith('..') && !rel.startsWith(sep) && !/^[a-z]:/i.test(rel));
};

export const isPlainObject = (value) => value !== null && typeof value === 'object' && !Array.isArray(value);

export const sleep = (ms) => new Promise((done) => setTimeout(done, ms));
