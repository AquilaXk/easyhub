// Opt-in shared V8 compile cache and jsdom loader settings for Node test runs.
// Uses Node's built-in bytecode cache (NODE_COMPILE_CACHE / module.enableCompileCache)
// so jsdom keeps all internal asset/worker paths intact without bundler fragility.
import { mkdirSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

export const JSDOM_CACHE_ENV = 'EASYHUB_TEST_CACHE_JSDOM';
export const JSDOM_CACHE_DIR_ENV = 'EASYHUB_TEST_JSDOM_CACHE_DIR';

const LOADER_URL = new URL('./jsdom-cache-loader.mjs', import.meta.url).href;

export function isJsdomCacheEnabled(flag = false, env = process.env) {
  if (flag === true) return true;
  const raw = String(env[JSDOM_CACHE_ENV] ?? '')
    .trim()
    .toLowerCase();
  return raw === '1' || raw === 'true' || raw === 'yes';
}

export function defaultJsdomCacheDir(env = process.env) {
  const custom = String(env[JSDOM_CACHE_DIR_ENV] ?? '').trim();
  if (custom) return custom;
  const safeVersion = process.version.replace(/[^A-Za-z0-9._-]/g, '_');
  return join(tmpdir(), `easyhub-jsdom-compile-cache-${safeVersion}`);
}

export function prepareJsdomCacheEnv({ enabled = false, env = process.env } = {}) {
  if (!isJsdomCacheEnabled(enabled, env)) return null;
  const dir = defaultJsdomCacheDir(env);
  try {
    mkdirSync(dir, { recursive: true });
  } catch {
    return null;
  }
  return {
    NODE_COMPILE_CACHE: env.NODE_COMPILE_CACHE || dir,
    [JSDOM_CACHE_DIR_ENV]: dir,
  };
}

export function jsdomCacheImportArg() {
  return `--import=${LOADER_URL}`;
}
