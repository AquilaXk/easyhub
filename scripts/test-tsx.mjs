// Root test loader: tsx, so a test can import TypeScript sources that live under node_modules (the workspace
// package @easyhub/protocol, reached through packages/protocol-client). Node's own type stripping refuses those files
// (ERR_UNSUPPORTED_NODE_MODULES_TYPE_STRIPPING).
//
// tsx fixes its transpile-cache directory (os.tmpdir()/tsx-<uid>) when it loads, so TEMP/TMP/TMPDIR point under
// node_modules/.cache/easyhub-tests only while tsx loads. Without this, scripts/lib/run-node-tests.mjs replaces
// TMPDIR with a fresh per-run scratch directory and forces cold re-transpilation on every test run and shard.
import { createRequire } from 'node:module';
import { join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const TEMP_VARIABLES = ['TEMP', 'TMP', 'TMPDIR'];

let tsxVersion;
try {
  ({ version: tsxVersion } = createRequire(import.meta.url)('tsx/package.json'));
} catch (error) {
  const code = error && typeof error === 'object' ? error.code : undefined;
  if (code === 'MODULE_NOT_FOUND' || code === 'ERR_MODULE_NOT_FOUND') {
    throw new Error(
      '[test-tsx] Cannot find "tsx" in repository node_modules. Run "npm run setup" (or "npm ci") first.',
      { cause: error }
    );
  }
  throw error;
}

// A shared/read-only dependency junction can use a checkout-owned persistent cache.
const cacheRoot = process.env.EASYHUB_TEST_TSX_CACHE_DIR
  ? join(resolve(process.env.EASYHUB_TEST_TSX_CACHE_DIR), `tsx-${tsxVersion}`)
  : fileURLToPath(new URL(`../node_modules/.cache/easyhub-tests/tsx-${tsxVersion}`, import.meta.url));
const saved = TEMP_VARIABLES.map((name) => [name, process.env[name]]);
for (const name of TEMP_VARIABLES) process.env[name] = cacheRoot;
try {
  await import('tsx');
} finally {
  for (const [name, value] of saved) {
    if (value === undefined) delete process.env[name];
    else process.env[name] = value;
  }
}
