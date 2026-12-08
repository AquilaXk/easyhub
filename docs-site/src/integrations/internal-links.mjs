// @ts-check
/**
 * Build-time internal link verifier for the EasyHub documentation site.
 *
 * Walks the generated static output in `dist/`, scans HTML tags in a single
 * linear pass to collect element `id`s and `href`/`src` targets, and fails
 * closed when any internal reference omits the configured base path
 * (`/easyhub`), points to a non-existent file, or targets a missing fragment.
 */
import { readdirSync, readFileSync, statSync } from "node:fs";
import { join, relative, sep } from "node:path";
import { fileURLToPath } from "node:url";

export const DEFAULT_SITE_ORIGIN = "https://aquilaxk.github.io";
export const DEFAULT_BASE_PATH = "/easyhub";

// WHY: Astro and Pagefind emit hashed/runtime bundles validated by their own pipelines.
const RUNTIME_ASSET_PREFIXES = ["/_astro/", "/pagefind/"];
// WHY: cap file count, directory depth, and per-file HTML bytes so adversarial inputs fail closed.
const MAX_DIST_FILES = 50_000;
const MAX_DIR_DEPTH = 64;
const MAX_HTML_BYTES = 16 * 1024 * 1024;
const EXPLICIT_SCHEME_RE = /^[a-z][a-z0-9+.-]*:/i;

const ENTITY_MAP = /** @type {Readonly<Record<string, string>>} */ (
  Object.freeze({
    amp: "&",
    apos: "'",
    gt: ">",
    lt: "<",
    nbsp: "\u00a0",
    quot: '"',
  })
);

/**
 * Normalize a base path to either `""` (site root) or `"/prefix"` without trailing slash.
 * @param {string} [basePath]
 */
export function normalizeBasePath(basePath = DEFAULT_BASE_PATH) {
  if (typeof basePath !== "string") return "";
  const trimmed = basePath.trim();
  let end = trimmed.length;
  while (end > 0 && trimmed.charCodeAt(end - 1) === 47) end -= 1;
  if (end === 0) return "";
  const clean = trimmed.slice(0, end);
  return clean.charCodeAt(0) === 47 ? clean : `/${clean}`;
}

/**
 * Decode standard HTML named and numeric character references in a single pass.
 * @param {string} value
 */
export function decodeEntities(value) {
  if (!value.includes("&")) return value;

  let out = "";
  let cursor = 0;
  const len = value.length;

  while (cursor < len) {
    const amp = value.indexOf("&", cursor);
    if (amp === -1) {
      out += value.slice(cursor);
      break;
    }
    out += value.slice(cursor, amp);

    const semi = value.indexOf(";", amp + 1);
    if (semi === -1 || semi - amp > 12) {
      out += "&";
      cursor = amp + 1;
      continue;
    }

    const token = value.slice(amp + 1, semi);
    let replacement = null;

    if (token.length > 1 && token.charCodeAt(0) === 35) {
      const second = token.charCodeAt(1);
      const isHex = second === 120 || second === 88;
      const digits = isHex ? token.slice(2) : token.slice(1);
      if (digits.length > 0 && (isHex ? /^[0-9a-f]+$/i : /^[0-9]+$/).test(digits)) {
        const codePoint = Number.parseInt(digits, isHex ? 16 : 10);
        const isSurrogate = codePoint >= 0xd800 && codePoint <= 0xdfff;
        if (codePoint >= 0 && codePoint <= 0x10ffff && !isSurrogate) {
          replacement = String.fromCodePoint(codePoint);
        }
      }
    } else if (/^[a-z]+$/i.test(token)) {
      replacement = ENTITY_MAP[token.toLowerCase()] ?? null;
    }

    if (replacement !== null) {
      out += replacement;
      cursor = semi + 1;
    } else {
      out += "&";
      cursor = amp + 1;
    }
  }

  return out;
}

/** @param {number} ch */
function isAsciiSpace(ch) {
  return ch === 32 || ch === 9 || ch === 10 || ch === 13 || ch === 12;
}

/** @param {number} ch */
function isTagNameChar(ch) {
  return (
    (ch >= 97 && ch <= 122) ||
    (ch >= 65 && ch <= 90) ||
    (ch >= 48 && ch <= 57) ||
    ch === 45 ||
    ch === 58
  );
}

/** @param {number} ch */
function isAttrNameBreak(ch) {
  return isAsciiSpace(ch) || ch === 61 || ch === 47 || ch === 62;
}

/**
 * Find the closing raw-text tag (`</script` or `</style`) in O(N) time with
 * zero substring allocations by matching ASCII characters case-insensitively.
 * @param {string} html
 * @param {number} from
 * @param {string} tagName Lowercase ASCII tag name (`script` or `style`).
 */
function findRawCloseTag(html, from, tagName) {
  const len = html.length;
  const tagLen = tagName.length;
  let idx = from;

  while (idx < len) {
    const found = html.indexOf("</", idx);
    if (found === -1) return len;
    const nameStart = found + 2;
    const after = nameStart + tagLen;
    if (after <= len) {
      let matched = true;
      for (let k = 0; k < tagLen; k += 1) {
        const ch = html.charCodeAt(nameStart + k);
        const lowerCh = ch >= 65 && ch <= 90 ? ch + 32 : ch;
        if (lowerCh !== tagName.charCodeAt(k)) {
          matched = false;
          break;
        }
      }
      if (matched) {
        const boundary = after < len ? html.charCodeAt(after) : 62;
        if (boundary === 62 || isAsciiSpace(boundary) || boundary === 47) {
          const closeBracket = html.indexOf(">", after);
          return closeBracket === -1 ? len : closeBracket + 1;
        }
      }
    }
    idx = nameStart;
  }
  return len;
}

/**
 * @typedef {{ ids: ReadonlySet<string>, links: readonly string[] }} PageScan
 * @typedef {{ page: string, href: string, reason: "missing-base-path" | "missing-page" | "missing-fragment" }} BrokenLink
 */

/**
 * Scan an HTML document in O(N) time without regex backtracking, collecting all
 * element `id` attributes and `href`/`src` link targets while skipping comments
 * and raw `<script>`/`<style>` bodies.
 * @param {string} html
 * @returns {PageScan}
 */
export function scanHtml(html) {
  /** @type {Set<string>} */
  const ids = new Set();
  /** @type {string[]} */
  const links = [];
  const len = html.length;
  let i = 0;

  while (i < len) {
    const lt = html.indexOf("<", i);
    if (lt === -1) break;
    i = lt + 1;
    if (i >= len) break;

    // Skip HTML comments (`<!-- ... -->`) and declarations (`<!...>`, `<?...>`).
    const first = html.charCodeAt(i);
    if (first === 33) {
      if (html.startsWith("!--", i)) {
        const endComment = html.indexOf("-->", i + 3);
        i = endComment === -1 ? len : endComment + 3;
      } else {
        const endDecl = html.indexOf(">", i + 1);
        i = endDecl === -1 ? len : endDecl + 1;
      }
      continue;
    }
    if (first === 63 || first === 47) {
      const endTag = html.indexOf(">", i + 1);
      i = endTag === -1 ? len : endTag + 1;
      continue;
    }

    // Parse opening tag name.
    const nameStart = i;
    while (i < len && isTagNameChar(html.charCodeAt(i))) i += 1;
    if (i === nameStart) continue;
    const tagName = html.slice(nameStart, i).toLowerCase();

    // Parse attributes on this opening tag.
    let selfClosing = false;
    while (i < len) {
      while (i < len && isAsciiSpace(html.charCodeAt(i))) i += 1;
      if (i >= len) break;

      const ch = html.charCodeAt(i);
      if (ch === 62) {
        i += 1;
        break;
      }
      if (ch === 47) {
        selfClosing = true;
        i += 1;
        continue;
      }
      selfClosing = false;

      const attrStart = i;
      while (i < len && !isAttrNameBreak(html.charCodeAt(i))) i += 1;
      const attrName = html.slice(attrStart, i).toLowerCase();

      while (i < len && isAsciiSpace(html.charCodeAt(i))) i += 1;
      if (i >= len || html.charCodeAt(i) !== 61) continue;
      i += 1; // consume '='
      while (i < len && isAsciiSpace(html.charCodeAt(i))) i += 1;
      if (i >= len) break;

      let attrValue = "";
      const quote = html.charCodeAt(i);
      if (quote === 34 || quote === 39) {
        i += 1;
        const valStart = i;
        const closeQuote = html.indexOf(quote === 34 ? '"' : "'", valStart);
        if (closeQuote === -1) {
          attrValue = html.slice(valStart);
          i = len;
        } else {
          attrValue = html.slice(valStart, closeQuote);
          i = closeQuote + 1;
        }
      } else {
        const valStart = i;
        while (i < len && !isAsciiSpace(html.charCodeAt(i)) && html.charCodeAt(i) !== 62) {
          i += 1;
        }
        attrValue = html.slice(valStart, i);
      }

      if (attrName === "id") {
        ids.add(decodeEntities(attrValue));
      } else if (attrName === "href" || attrName === "src") {
        links.push(attrValue);
      }
    }

    // Skip raw text bodies of <script> and <style> elements.
    if (!selfClosing && (tagName === "script" || tagName === "style")) {
      i = findRawCloseTag(html, i, tagName);
    }
  }

  return { ids, links };
}

/**
 * Compute the canonical public URL for a dist-relative page path.
 * @param {string} page
 * @param {{ siteOrigin?: string, basePath?: string }} [options]
 */
export function pageUrl(page, options = {}) {
  const origin = (options.siteOrigin ?? DEFAULT_SITE_ORIGIN).replace(/\/+$/, "");
  const base = normalizeBasePath(options.basePath ?? DEFAULT_BASE_PATH);
  const cleanPage = page.endsWith("index.html") ? page.slice(0, -"index.html".length) : page;
  return `${origin}${base}${cleanPage}`;
}

/**
 * Classify an attribute link relative to a built page.
 * Returns null for external origins, runtime bundles, or non-HTTP schemes;
 * otherwise returns the dist-relative path, decoded fragment, and whether
 * the configured base prefix was missing.
 * @param {string} value
 * @param {string} baseUrl
 * @param {{ siteOrigin?: string, basePath?: string }} [options]
 * @returns {{ path: string, fragment: string, missingBase?: boolean } | null}
 */
export function internalTarget(value, baseUrl, options = {}) {
  const raw = decodeEntities(value).trim();
  if (raw === "") return null;

  const schemeMatch = EXPLICIT_SCHEME_RE.exec(raw);
  if (schemeMatch) {
    const scheme = schemeMatch[0].slice(0, -1).toLowerCase();
    if (scheme !== "http" && scheme !== "https") return null;
  }

  let canonicalHost;
  try {
    canonicalHost = new URL(options.siteOrigin ?? DEFAULT_SITE_ORIGIN).hostname;
  } catch {
    return null;
  }

  let resolved;
  try {
    resolved = new URL(raw, baseUrl);
  } catch {
    return null;
  }

  if (resolved.protocol !== "http:" && resolved.protocol !== "https:") return null;
  if (resolved.hostname !== canonicalHost) return null;

  const base = normalizeBasePath(options.basePath ?? DEFAULT_BASE_PATH);
  let distPath = resolved.pathname;

  if (base !== "") {
    if (distPath === base) {
      distPath = "/";
    } else if (distPath.startsWith(`${base}/`)) {
      distPath = distPath.slice(base.length);
    } else {
      return { path: distPath, fragment: "", missingBase: true };
    }
  }

  for (const prefix of RUNTIME_ASSET_PREFIXES) {
    if (distPath.startsWith(prefix)) return null;
  }

  let fragment = "";
  if (resolved.hash.length > 1) {
    const rawHash = resolved.hash.slice(1);
    try {
      fragment = decodeURIComponent(rawHash);
    } catch {
      fragment = rawHash;
    }
  }

  try {
    distPath = decodeURI(distPath);
  } catch {
    // Preserve raw path so invalid percent-encoding fails closed during file lookup.
  }

  return { path: distPath, fragment };
}

/**
 * Resolve a dist-relative route path against the set of built static files.
 * @param {ReadonlySet<string>} files
 * @param {string} path
 */
export function resolveFile(files, path) {
  if (files.has(path)) return path;
  const withoutTrailing = path.replace(/\/+$/, "");
  const directoryIndex = `${withoutTrailing}/index.html`;
  if (files.has(directoryIndex)) return directoryIndex;
  if (withoutTrailing !== "") {
    const directHtml = `${withoutTrailing}.html`;
    if (files.has(directHtml)) return directHtml;
  }
  return null;
}

/**
 * Validate all collected links across scanned pages against the built file set.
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
    const originUrl = pageUrl(page, options);
    for (const href of scan.links) {
      const target = internalTarget(href, originUrl, options);
      if (!target) continue;
      checked += 1;

      if (target.missingBase) {
        broken.push({ page, href, reason: "missing-base-path" });
        continue;
      }

      const matchedFile = resolveFile(files, target.path);
      if (!matchedFile) {
        broken.push({ page, href, reason: "missing-page" });
        continue;
      }

      if (target.fragment === "" || !matchedFile.endsWith(".html")) continue;
      const targetIds = pages.get(matchedFile)?.ids;
      if (!targetIds?.has(target.fragment)) {
        broken.push({ page, href, reason: "missing-fragment" });
      }
    }
  }

  return { checked, broken };
}

/**
 * Walk a static build directory iteratively with explicit upper bounds on file
 * count and nesting depth, ignoring symlinks so loops cannot escape or stall.
 * @param {string} rootDir
 */
function collectBuiltFiles(rootDir) {
  /** @type {string[]} */
  const found = [];
  /** @type {Array<{ dir: string, depth: number }>} */
  const stack = [{ dir: rootDir, depth: 0 }];

  while (stack.length > 0) {
    const current = /** @type {{ dir: string, depth: number }} */ (stack.pop());
    if (current.depth > MAX_DIR_DEPTH) {
      throw new Error(`Built docs directory exceeds ${MAX_DIR_DEPTH} nesting depth limit`);
    }

    for (const entry of readdirSync(current.dir, { withFileTypes: true })) {
      if (entry.isSymbolicLink()) continue;
      const fullPath = join(current.dir, entry.name);
      if (entry.isDirectory()) {
        stack.push({ dir: fullPath, depth: current.depth + 1 });
      } else if (entry.isFile()) {
        found.push(fullPath);
        if (found.length > MAX_DIST_FILES) {
          throw new Error(`Built docs directory exceeds ${MAX_DIST_FILES} file safety limit`);
        }
      }
    }
  }
  return found;
}

/**
 * Astro integration that verifies every generated internal link on `astro:build:done`.
 * @param {{ siteOrigin?: string, basePath?: string }} [options]
 * @returns {import("astro").AstroIntegration}
 */
export default function internalLinks(options = {}) {
  return {
    name: "easyhub-internal-links",
    hooks: {
      "astro:build:done": ({ dir, logger }) => {
        const rootDir = fileURLToPath(dir);
        /** @type {Set<string>} */
        const files = new Set();
        /** @type {Map<string, PageScan>} */
        const pages = new Map();

        for (const absPath of collectBuiltFiles(rootDir)) {
          const relPath = `/${relative(rootDir, absPath).split(sep).join("/")}`;
          files.add(relPath);
          if (!relPath.endsWith(".html")) continue;

          const size = statSync(absPath).size;
          if (size > MAX_HTML_BYTES) {
            throw new Error(`HTML file ${relPath} exceeds ${MAX_HTML_BYTES} byte scan limit`);
          }
          pages.set(relPath, scanHtml(readFileSync(absPath, "utf8")));
        }

        const { checked, broken } = checkInternalLinks(files, pages, options);
        if (broken.length === 0) {
          logger.info(`checked ${checked} internal links across ${pages.size} pages`);
          return;
        }

        const report = broken
          .map((item) => `  ${item.page} -> ${item.href} (${item.reason})`)
          .join("\n");
        throw new Error(
          `${broken.length} broken internal link(s) in the generated site:\n${report}`,
        );
      },
    },
  };
}
