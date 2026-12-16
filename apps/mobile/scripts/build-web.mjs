// Builds the bundled shell page (QR / paste pairing screen) into www/. The UI
// after pairing is NOT bundled: the WebView navigates to the relay.
import { cpSync, mkdirSync, rmSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { build } from 'esbuild';

import { resolveMobileRelayOrigin } from './relay-origin.mjs';

const root = dirname(dirname(fileURLToPath(import.meta.url)));
const out = join(root, 'www');
let relayOrigin;
try {
  relayOrigin = resolveMobileRelayOrigin(process.env.EASYHUB_MOBILE_RELAY_ORIGIN);
} catch (error) {
  console.error(`[mobile] ${error instanceof Error ? error.message : String(error)}`);
  process.exit(1);
}

rmSync(out, { recursive: true, force: true });
mkdirSync(join(out, 'assets'), { recursive: true });
await build({
  entryPoints: [join(root, 'src', 'main.ts')],
  outfile: join(out, 'assets', 'main.js'),
  bundle: true,
  format: 'esm',
  target: ['es2022', 'safari15', 'chrome100'],
  minify: true,
  logLevel: 'info',
  // Empty means the build names no relay; a configured origin was validated
  // and normalized above.
  define: { __EASYHUB_RELAY_ORIGIN__: JSON.stringify(relayOrigin) },
});
cpSync(join(root, 'src', 'index.html'), join(out, 'index.html'));
cpSync(join(root, '..', 'desktop', 'src', 'renderer', 'public', 'easyhub.svg'), join(out, 'easyhub.svg'));
cpSync(join(root, '..', '..', 'design', 'brand', 'easyhub-ribbon.svg'), join(out, 'easyhub-logo-titanium.svg'));
console.log(`[mobile] built shell -> ${out}`);
