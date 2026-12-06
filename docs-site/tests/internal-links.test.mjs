import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import { join, relative, sep } from "node:path";
import { describe, it } from "node:test";
import { fileURLToPath } from "node:url";
import {
  checkInternalLinks,
  decodeEntities,
  internalTarget,
  normalizeBasePath,
  resolveFile,
  scanHtml,
} from "../src/integrations/internal-links.mjs";

const OPTIONS = { siteOrigin: "https://aquilaxk.github.io", basePath: "/easyhub" };

describe("internal-links unit tests", () => {
  it("normalizes base paths consistently", () => {
    assert.equal(normalizeBasePath("/easyhub/"), "/easyhub");
    assert.equal(normalizeBasePath("easyhub"), "/easyhub");
    assert.equal(normalizeBasePath("/"), "");
    assert.equal(normalizeBasePath(""), "");
  });

  it("decodes named, decimal, and hex HTML entities", () => {
    assert.equal(decodeEntities("&#47;easyhub&#x2f;guides&amp;x=1"), "/easyhub/guides&x=1");
    assert.equal(decodeEntities("&lt;a&gt;&quot;ok&quot;"), '<a>"ok"');
  });

  it("ignores external hosts and non-HTTP schemes", () => {
    const base = "https://aquilaxk.github.io/easyhub/";
    assert.equal(internalTarget("https://github.com/AquilaXk/easyhub", base, OPTIONS), null);
    assert.equal(internalTarget("mailto:support@aquilaxk.site", base, OPTIONS), null);
    assert.equal(internalTarget("javascript:void(0)", base, OPTIONS), null);
    assert.equal(internalTarget("data:image/svg+xml,<svg/>", base, OPTIONS), null);
    assert.equal(internalTarget("", base, OPTIONS), null);
  });

  it("flags internal links missing the /easyhub base prefix", () => {
    const base = "https://aquilaxk.github.io/easyhub/";
    const target = internalTarget("/guides/context-efficiency/", base, OPTIONS);
    assert.deepEqual(target, {
      path: "/guides/context-efficiency/",
      fragment: "",
      missingBase: true,
    });
  });

  it("strips /easyhub base prefix and preserves fragments", () => {
    const base = "https://aquilaxk.github.io/easyhub/";
    const target = internalTarget("/easyhub/getting-started/#supported-providers", base, OPTIONS);
    assert.deepEqual(target, {
      path: "/getting-started/",
      fragment: "supported-providers",
    });
  });

  it("ignores Astro and Pagefind runtime asset prefixes", () => {
    const base = "https://aquilaxk.github.io/easyhub/";
    assert.equal(internalTarget("/easyhub/_astro/app.css", base, OPTIONS), null);
    assert.equal(internalTarget("/easyhub/pagefind/pagefind-ui.js", base, OPTIONS), null);
  });

  it("detects missing base path, missing page, and missing fragment", () => {
    const files = new Set(["/index.html", "/getting-started/index.html"]);
    const pages = new Map([
      [
        "/index.html",
        scanHtml(`
          <a href="/easyhub/getting-started/#supported-providers">ok</a>
          <a href="/getting-started/">missing base</a>
          <a href="/easyhub/does-not-exist/">missing page</a>
          <a href="/easyhub/getting-started/#nope">missing fragment</a>
        `),
      ],
      ["/getting-started/index.html", scanHtml('<h2 id="supported-providers">Providers</h2>')],
    ]);

    const { checked, broken } = checkInternalLinks(files, pages, OPTIONS);
    assert.equal(checked, 4);
    assert.deepEqual(broken, [
      { page: "/index.html", href: "/getting-started/", reason: "missing-base-path" },
      { page: "/index.html", href: "/easyhub/does-not-exist/", reason: "missing-page" },
      { page: "/index.html", href: "/easyhub/getting-started/#nope", reason: "missing-fragment" },
    ]);
  });

  it("resolves index.html and .html targets cleanly", () => {
    const files = new Set(["/index.html", "/404.html", "/getting-started/index.html"]);
    assert.equal(resolveFile(files, "/"), "/index.html");
    assert.equal(resolveFile(files, "/getting-started/"), "/getting-started/index.html");
    assert.equal(resolveFile(files, "/getting-started"), "/getting-started/index.html");
    assert.equal(resolveFile(files, "/404"), "/404.html");
    assert.equal(resolveFile(files, "/missing"), null);
  });
});

describe("built dist/ verification", () => {
  it("contains zero broken links or missing /easyhub prefixes in dist/", () => {
    const distDir = fileURLToPath(new URL("../dist", import.meta.url));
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
  });
});
