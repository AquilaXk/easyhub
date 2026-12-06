// @ts-check
// Adapted from opencodex (https://github.com/lidge-jun/opencodex), MIT License.
/**
 * Build-time internal link checker for the EasyHub docs site.
 *
 * Scans every generated HTML file in `dist/` and fails the build when an
 * internal `href` or `src` is missing the configured GitHub Pages base path
 * (`/easyhub`), names a file the build did not produce, or targets a fragment
 * ID the destination page does not define.
 */
import { readdirSync, readFileSync } from "node:fs";
import { join, relative, sep } from "node:path";
import { fileURLToPath } from "node:url";

export const DEFAULT_SITE_ORIGIN = "https://aquilaxk.github.io";
export const DEFAULT_BASE_PATH = "/easyhub";

const UNCHECKED_PREFIXES = ["/_astro/", "/pagefind/"];

const NAMED_ENTITIES = /** @type {Record<string, string>} */ ({
  amp: "&",
  quot: '"',
  apos: "'",
  lt: "<",
  gt: ">",
  nbsp: "\u00a0",
});

/**
 * Normalize a base path to either "" (site root) or "/segment" without trailing slash.
 * @param {string} basePath
 */
export function normalizeBasePath(basePath = DEFAULT_BASE_PATH) {
  if (typeof basePath !== "string") return "";
  const trimmed = basePath.trim().replace(/\/+$/, "");
  if (trimmed === "" || trimmed === "/") return "";
  return trimmed.startsWith("/") ? trimmed : "/" + trimmed;
}

/**
 * Decode HTML named and numeric character references inside attribute values.
 * @param {string} value
 */
export function decodeEntities(value) {
  return value.replace(/&(#x[0-9a-f]+|#[0-9]+|[a-z]+);/gi, (whole, body) => {
    if (body[0] === "#") {
      const code =
        body[1] === "x" || body[1] === "X"
          ? parseInt(body.slice(2), 16)
          : parseInt(body.slice(1), 10);
      return Number.isFinite(code) && code <= 0x10ffff ? String.fromCodePoint(code) : whole;
    }
    return NAMED_ENTITIES[body.toLowerCase()] ?? whole;
  });
}

const ATTRIBUTE = /\s(href|src|id)\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s"'=<>\x60]+))/gi;

/**
 * Public URL for a dist-relative page path (leading slash, e.g. `/getting-started/index.html`).
 * @param {string} page
 * @param {{ siteOrigin?: string, basePath?: string }} [options]
 */
export function pageUrl(page, options = {}) {
  const origin = (options.siteOrigin ?? DEFAULT_SITE_ORIGIN).replace(/\/+$/, "");
  const base = normalizeBasePath(options.basePath ?? DEFAULT_BASE_PATH);
  return origin + base + page.replace(/index\.html$/, "");
}

/**
 * Reduce an href/src to a dist-relative path + fragment, or flag missing base prefix,
 * or return null when the link targets an external host or non-HTTP scheme.
 * @param {string} value
 * @param {string} baseUrl
 * @param {{ siteOrigin?: string, basePath?: string }} [options]
 * @returns {{ path: string, fragment: string, missingBase?: boolean } | null}
 */
export function internalTarget(value, baseUrl, options = {}) {
  const raw = decodeEntities(value).trim();
  if (raw === "" || /^(mailto|data|javascript|tel):/i.test(raw)) return null;

  let canonicalHost;
  try {
    canonicalHost = new URL(options.siteOrigin ?? DEFAULT_SITE_ORIGIN).hostname;
  } catch {
    return null;
  }

  let url;
  try {
    url = new URL(raw, baseUrl);
  } catch {
    return null;
  }
  if (url.hostname !== canonicalHost) return null;

  const base = normalizeBasePath(options.basePath ?? DEFAULT_BASE_PATH);
  let path = url.pathname;

  if (base !== "") {
    if (path === base) {
      path = "/";
    } else if (path.startsWith(base + "/")) {
      path = path.slice(base.length);
    } else {
      return { path, fragment: "", missingBase: true };
    }
  }

  if (UNCHECKED_PREFIXES.some((prefix) => path.startsWith(prefix))) return null;

  let fragment = "";
  if (url.hash.length > 1) {
    try {
      fragment = decodeURIComponent(url.hash.slice(1));
    } catch {
      fragment = url.hash.slice(1);
    }
  }

  try {
    path = decodeURI(path);
  } catch {
    // Keep encoded form; resolution will fail closed if it does not match a file.
  }

  return { path, fragment };
}

/**
 * Resolve a dist-relative path against the generated file set.
 * @param {ReadonlySet<string>} files
 * @param {string} path
 */
export function resolveFile(files, path) {
  if (files.has(path)) return path;
  const trimmed = path.replace(/\/+$/, "");
  if (files.has(trimmed + "/index.html")) return trimmed + "/index.html";
  if (trimmed !== "" && files.has(trimmed + ".html")) return trimmed + ".html";
  return null;
}

/**
 * @typedef {{ ids: ReadonlySet<string>, links: readonly string[] }} PageScan
 * @typedef {{ page: string, href: string, reason: "missing-base-path" | "missing-page" | "missing-fragment" }} BrokenLink
 */

/**
 * @param {string} html
 * @returns {PageScan}
 */
export function scanHtml(html) {
  const ids = new Set();
  const links = [];
  for (const match of html.matchAll(ATTRIBUTE)) {
    const value = match[2] ?? match[3] ?? match[4] ?? "";
    if (match[1].toLowerCase() === "id") ids.add(decodeEntities(value));
    else links.push(value);
  }
  return { ids, links };
}

/**
 * @param {ReadonlySet<string>} files
 * @param {ReadonlyMap<string, PageScan>} pages
 * @param {{ siteOrigin?: string, basePath?: string }} [options]
 * @returns {{ checked: number, broken: BrokenLink[] }}
 */
export function checkInternalLinks(files, pages, options = {}) {
  /** @type {BrokenLink[]} */
  const broken = [];
  let checked = 0;

  for (const [page, scan] of pages) {
    const currentUrl = pageUrl(page, options);
    for (const href of scan.links) {
      const target = internalTarget(href, currentUrl, options);
      if (!target) continue;
      checked += 1;
      if (target.missingBase) {
        broken.push({ page, href, reason: "missing-base-path" });
        continue;
      }
      const file = resolveFile(files, target.path);
      if (!file) {
        broken.push({ page, href, reason: "missing-page" });
        continue;
      }
      if (target.fragment === "" || !file.endsWith(".html")) continue;
      const ids = pages.get(file)?.ids;
      if (!ids?.has(target.fragment)) {
        broken.push({ page, href, reason: "missing-fragment" });
      }
    }
  }

  return { checked, broken };
}

/** @param {string} dir */
function listFiles(dir) {
  /** @type {string[]} */
  const out = [];
  for (const entry of readdirSync(dir, { withFileTypes: true, recursive: true })) {
    if (entry.isFile()) out.push(join(entry.parentPath, entry.name));
  }
  return out;
}

/**
 * @param {{ siteOrigin?: string, basePath?: string }} [options]
 * @returns {import("astro").AstroIntegration}
 */
export default function internalLinks(options = {}) {
  return {
    name: "easyhub-internal-links",
    hooks: {
      "astro:build:done": ({ dir, logger }) => {
        const root = fileURLToPath(dir);
        const files = new Set();
        /** @type {Map<string, PageScan>} */
        const pages = new Map();
        for (const absolute of listFiles(root)) {
          const rel = "/" + relative(root, absolute).split(sep).join("/");
          files.add(rel);
          if (rel.endsWith(".html")) {
            pages.set(rel, scanHtml(readFileSync(absolute, "utf8")));
          }
        }
        const { checked, broken } = checkInternalLinks(files, pages, options);
        if (broken.length === 0) {
          logger.info("checked " + checked + " internal links across " + pages.size + " pages");
          return;
        }
        const lines = broken.map((b) => "  " + b.page + " -> " + b.href + " (" + b.reason + ")");
        throw new Error(
          broken.length + " broken internal link(s) in the generated site:\n" + lines.join("\n"),
        );
      },
    },
  };
}
