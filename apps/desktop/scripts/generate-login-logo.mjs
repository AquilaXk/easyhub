// Writes native/core/crates/easyhub-core-api/assets/login-logo.svg from
// design/brand/easyhub-ribbon.svg. The loopback sign-in callback page inlines
// the asset, so the page carries the approved ribbon master byte for byte.
// `--check` writes nothing and exits 1 when the committed asset differs.
import { readFileSync, writeFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { parsePath, parseSvg } from './brand-svg.mjs';

const master = new URL('../../../design/brand/easyhub-ribbon.svg', import.meta.url);
const target = new URL('../../../native/core/crates/easyhub-core-api/assets/login-logo.svg', import.meta.url);

const svg = parseSvg('easyhub-ribbon.svg');
if (svg.elements.length === 0) throw new Error('easyhub-ribbon.svg has no elements');
for (const element of svg.elements) {
  if (element.kind !== 'path' || !element.d) throw new Error(`easyhub-ribbon.svg has an unsupported <${element.kind}>`);
  parsePath(element.d);
}
const expected = readFileSync(master, 'utf8');

const check = process.argv.includes('--check');
let current = null;
try {
  current = readFileSync(target, 'utf8');
} catch {}
const upToDate = current === expected;
if (upToDate) process.exit(0);
if (check) {
  console.error(`${fileURLToPath(target)} is out of date; run scripts/generate-login-logo.mjs`);
  process.exit(1);
}
writeFileSync(target, expected);
