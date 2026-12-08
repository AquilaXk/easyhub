import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { describe, it } from "node:test";
import { pathToFileURL } from "node:url";
import internalLinks, {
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

  it("ignores HTML comments and raw script/style bodies while keeping script src attributes", () => {
    const scan = scanHtml(`
      <!-- <a href="/comment-broken/">ignored</a> -->
      <script src="/easyhub/app.js">const x = '<a href="/script-broken/">no</a>';</script>
      <style>/* <a href="/style-broken/">no</a> */</style>
      <A HREF='/easyhub/getting-started/' ID=Hero>Go</A>
    `);
    assert.deepEqual(scan.links, ["/easyhub/app.js", "/easyhub/getting-started/"]);
    assert.equal(scan.ids.has("Hero"), true);
  });

  it("rejects out-of-range and surrogate entities fail-closed without throwing", () => {
    assert.equal(decodeEntities("&#xd800;&#x110000;&#9999999;"), "&#xd800;&#x110000;&#9999999;");
    const target = internalTarget("/easyhub/bad%ZZpath/#%ZZ", "https://aquilaxk.github.io/easyhub/", OPTIONS);
    assert.deepEqual(target, { path: "/bad%ZZpath/", fragment: "%ZZ" });
  });

  it("validates relative links with colons in fragments/queries while skipping real non-HTTP schemes", () => {
    const base = "https://aquilaxk.github.io/easyhub/";
    assert.deepEqual(internalTarget("#section:1", base, OPTIONS), {
      path: "/",
      fragment: "section:1",
    });
    assert.deepEqual(internalTarget("?filter=a:b", base, OPTIONS), {
      path: "/",
      fragment: "",
    });
    assert.deepEqual(internalTarget("getting-started.html#part:2", base, OPTIONS), {
      path: "/getting-started.html",
      fragment: "part:2",
    });
    assert.equal(internalTarget("tel:+1234567890", base, OPTIONS), null);
    assert.equal(internalTarget("custom+scheme-1.0:payload", base, OPTIONS), null);

    const files = new Set(["/index.html"]);
    const pages = new Map([["/index.html", scanHtml('<a href="#missing:anchor">jump</a>')]]);
    const { checked, broken } = checkInternalLinks(files, pages, OPTIONS);
    assert.equal(checked, 1);
    assert.deepEqual(broken, [
      { page: "/index.html", href: "#missing:anchor", reason: "missing-fragment" },
    ]);
  });

  it("skips mixed-case raw script/style close tags and unclosed raw tags linearly", () => {
    const scan = scanHtml(`
      <SCRIPT src="/easyhub/ok.js">const x = '<a href="/fake1/">no</a>';</ScRiPt >
      <STYLE>/* <a href="/fake2/">no</a> */</StYlE>
      <a href="/easyhub/after/">after</a>
      <script>const unclosed = '<a href="/fake3/">no</a>';
    `);
    assert.deepEqual(scan.links, ["/easyhub/ok.js", "/easyhub/after/"]);
  });
});

describe("astro:build:done integration hook", () => {
  it("passes on a built directory with valid internal links and fails closed on broken links", () => {
    const dir = mkdtempSync(join(tmpdir(), "easyhub-docs-links-"));
    try {
      mkdirSync(join(dir, "getting-started"), { recursive: true });
      writeFileSync(
        join(dir, "index.html"),
        '<a href="/easyhub/getting-started/#providers">Providers</a>',
      );
      writeFileSync(
        join(dir, "getting-started", "index.html"),
        '<h2 id="providers">Providers</h2>',
      );
      const logs = [];
      const integration = internalLinks(OPTIONS);
      integration.hooks["astro:build:done"]({
        dir: pathToFileURL(dir),
        logger: { info: (msg) => logs.push(msg) },
      });
      assert.equal(logs.length, 1);
      assert.match(logs[0], /checked 1 internal links across 2 pages/);

      writeFileSync(
        join(dir, "index.html"),
        '<a href="/getting-started/">missing base</a><a href="/easyhub/missing/">nope</a>',
      );
      assert.throws(
        () =>
          integration.hooks["astro:build:done"]({
            dir: pathToFileURL(dir),
            logger: { info: () => {} },
          }),
        /2 broken internal link\(s\)/,
      );
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });
});
