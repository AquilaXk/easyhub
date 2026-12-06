// Post-build verifier for the generated docs-site/dist/ output.
// Runs after `astro build` (locally via `npm run verify:dist` or in deploy-docs.yml)
// so unit tests in `docs-site/tests/*.test.mjs` stay clean-checkout safe.
import assert from "node:assert/strict";
import { existsSync, readdirSync, readFileSync } from "node:fs";
import { join, relative, sep } from "node:path";
import { fileURLToPath } from "node:url";
import {
  checkInternalLinks,
  DEFAULT_BASE_PATH,
  DEFAULT_SITE_ORIGIN,
  scanHtml,
} from "../src/integrations/internal-links.mjs";

const OPTIONS = { siteOrigin: DEFAULT_SITE_ORIGIN, basePath: DEFAULT_BASE_PATH };
const distDir = fileURLToPath(new URL("../dist", import.meta.url));

assert.ok(existsSync(distDir), `docs-site/dist does not exist at ${distDir}; run astro build first`);

const files = new Set();
const pages = new Map();
for (const entry of readdirSync(distDir, { withFileTypes: true, recursive: true })) {
  if (!entry.isFile()) continue;
  const abs = join(entry.parentPath, entry.name);
  const rel = "/" + relative(distDir, abs).split(sep).join("/");
  files.add(rel);
  if (rel.endsWith(".html")) {
    pages.set(rel, scanHtml(readFileSync(abs, "utf8")));
  }
}

assert.ok(pages.size >= 20, `expected built docs pages, got ${pages.size}`);
const { checked, broken } = checkInternalLinks(files, pages, OPTIONS);
assert.ok(checked > 500, `expected >500 checked links, got ${checked}`);
assert.deepEqual(broken, []);
console.log(`verified ${checked} internal links across ${pages.size} built pages in ${distDir}`);
