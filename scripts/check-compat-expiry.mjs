#!/usr/bin/env node
// Deterministic verifier for compatibility-shim expiry markers:
//   // COMPAT(<name>): added in v<version>, remove after YYYY-MM-DD
//
// Usage:
//   node scripts/check-compat-expiry.mjs [--today=YYYY-MM-DD] [--warn-only]
//
// Exits non-zero on any malformed COMPAT comment marker, and on expired markers unless
// `--warn-only` is passed.

import { spawnSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const COMMENT_COMPAT_RE = /^\s*(?:\/\/|#|\/\*|\*)\s*COMPAT\(/;
const TAG_RE =
  /COMPAT\(([a-z0-9][a-z0-9_-]{0,63})\):\s*added in (v\d+(?:\.\d+){0,2}),\s*remove after (\d{4}-\d{2}-\d{2})(?:\s|$|\*\/)/;

const SCAN_PREFIXES = ['native/', 'packages/', 'src/', 'apps/', 'scripts/'];
const SCAN_EXTS = new Set(['.rs', '.ts', '.tsx', '.js', '.mjs', '.cjs', '.py', '.sh', '.ps1']);
// WHY: Skip huge vendored or generated files; every real source file with a COMPAT shim is well below 2 MiB.
const MAX_FILE_BYTES = 2 * 1024 * 1024;

export function isValidCalendarDate(dateStr) {
  if (!/^\d{4}-\d{2}-\d{2}$/.test(dateStr)) return false;
  const [year, month, day] = dateStr.split('-').map(Number);
  if (year < 2000 || year > 2999 || month < 1 || month > 12) return false;
  const isLeap = (year % 4 === 0 && year % 100 !== 0) || year % 400 === 0;
  const days = [0, 31, isLeap ? 29 : 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31][month];
  return day >= 1 && day <= days;
}

export function parseCompatCommentLine(line) {
  if (!COMMENT_COMPAT_RE.test(line)) return null;
  const match = line.match(TAG_RE);
  if (!match) {
    return {
      ok: false,
      error: 'malformed COMPAT tag (expected `COMPAT(<name>): added in v<version>, remove after YYYY-MM-DD`)',
    };
  }
  const [, name, addedIn, removeAfter] = match;
  if (!isValidCalendarDate(removeAfter)) {
    return { ok: false, error: `invalid calendar date '${removeAfter}'` };
  }
  return { ok: true, name, addedIn, removeAfter };
}

export function scanText(text, filePath, today) {
  const active = [];
  const expired = [];
  const malformed = [];
  const lines = text.split(/\r?\n/);
  for (let idx = 0; idx < lines.length; idx++) {
    const parsed = parseCompatCommentLine(lines[idx]);
    if (!parsed) continue;
    const location = `${filePath}:${idx + 1}`;
    if (!parsed.ok) {
      malformed.push({ location, error: parsed.error, line: lines[idx].trim() });
      continue;
    }
    const entry = { location, ...parsed };
    if (today > parsed.removeAfter) {
      expired.push(entry);
    } else {
      active.push(entry);
    }
  }
  return { active, expired, malformed };
}

function listTrackedFiles(root) {
  const res = spawnSync('git', ['ls-files', '--', ...SCAN_PREFIXES], {
    cwd: root,
    encoding: 'utf8',
    maxBuffer: 16 * 1024 * 1024,
  });
  if (res.status !== 0) {
    throw new Error(`git ls-files failed: ${res.stderr}`);
  }
  return res.stdout
    .split(/\r?\n/)
    .filter(Boolean)
    .filter((rel) => !rel.startsWith('native/core/vendor/') && SCAN_EXTS.has(path.extname(rel)));
}

export function scanRepository(root, today) {
  const files = listTrackedFiles(root);
  const summary = { filesScanned: 0, active: [], expired: [], malformed: [] };
  for (const rel of files) {
    const full = path.join(root, rel);
    let stat;
    try {
      stat = fs.statSync(full);
    } catch {
      continue;
    }
    if (!stat.isFile() || stat.size > MAX_FILE_BYTES) continue;
    summary.filesScanned++;
    const content = fs.readFileSync(full, 'utf8');
    if (!content.includes('COMPAT(')) continue;
    const found = scanText(content, rel, today);
    summary.active.push(...found.active);
    summary.expired.push(...found.expired);
    summary.malformed.push(...found.malformed);
  }
  return summary;
}

function defaultToday() {
  return new Date().toISOString().slice(0, 10);
}

function main() {
  const args = process.argv.slice(2);
  let today = defaultToday();
  let warnOnly = false;
  for (const arg of args) {
    if (arg === '--warn-only') {
      warnOnly = true;
    } else if (arg.startsWith('--today=')) {
      today = arg.slice('--today='.length);
    } else {
      console.error(`[compat-expiry] unknown argument: ${arg}`);
      process.exit(2);
    }
  }
  if (!isValidCalendarDate(today)) {
    console.error(`[compat-expiry] invalid --today date: ${today}`);
    process.exit(2);
  }

  const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
  const result = scanRepository(root, today);

  for (const item of result.malformed) {
    console.error(`[compat-expiry] MALFORMED ${item.location}: ${item.error}\n    ${item.line}`);
  }
  for (const item of result.expired) {
    const level = warnOnly ? 'WARN' : 'EXPIRED';
    console.error(
      `[compat-expiry] ${level} ${item.location}: COMPAT(${item.name}) added in ${item.addedIn}, remove after ${item.removeAfter} (today=${today})`
    );
  }

  console.log(
    `[compat-expiry] scanned ${result.filesScanned} files: ${result.active.length} active, ${result.expired.length} expired, ${result.malformed.length} malformed (today=${today})`
  );

  if (result.malformed.length > 0 || (!warnOnly && result.expired.length > 0)) {
    process.exit(1);
  }
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  main();
}
