#!/usr/bin/env node
// Sets the release version of the Rust workspace: `native/core/Cargo.toml` [workspace.package] `version` (what `easyhubd
// --version` prints) and the same version of every workspace crate in `native/core/Cargo.lock`, so a `--locked` build
// accepts it. Deploy runs it beside `npm version`; `scripts/check-release-version.mjs` is the check that the three
// versions (root, desktop, workspace) agree afterwards.
//   node scripts/set-core-version.mjs 1.4.6
import { readdir, readFile, writeFile } from 'node:fs/promises';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

import { workspaceVersion } from './check-release-version.mjs';

const DEFAULT_ROOT = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const STRICT = /^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$/;
// Every lock that carries the workspace's crates: the workspace's own, and those of the crates outside it that link core
// crates by path (the desktop's main-process module, and easyhub-spawn, whose `core` feature takes six of them). A lock left
// at the old version fails that crate's `--locked` build of the release commit.
export const CORE_VERSION_LOCKS = ['native/core/Cargo.lock', 'native/easyhub-main-native/Cargo.lock', 'native/easyhub-spawn/Cargo.lock'];
const escapeRegExp = (text) => text.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');

/** Directories of a crate that hold no crate of the workspace. */
const NOT_CRATE_DIRS = new Set(['src', 'tests', 'benches', 'examples', 'target', 'node_modules']);

/**
 * The names of the workspace crates that take the release version: the crates under `native/core/crates` (nested ones such as
 * `easyhub-rt/feature-off` too) whose manifest says `version.workspace = true`. A crate with a version of its own (a native
 * tool's mirror, the workspace hack) is not among them, even when its version equals the release's (both start at 0.1.0).
 */
export async function workspaceMembers(root = DEFAULT_ROOT) {
  const names = [];
  const visit = async (dir) => {
    const manifestPath = join(dir, 'Cargo.toml');
    const manifest = await readFile(manifestPath, 'utf8').catch(() => '');
    if (/^version\.workspace\s*=\s*true\b/m.test(manifest)) {
      const name = /^name\s*=\s*"([^"]+)"/m.exec(manifest)?.[1];
      if (!name) throw new Error(`no [package] name in ${manifestPath}`);
      names.push(name);
    }
    for (const entry of await readdir(dir, { withFileTypes: true })) {
      if (entry.isDirectory() && !NOT_CRATE_DIRS.has(entry.name)) await visit(join(dir, entry.name));
    }
  };
  await visit(join(root, 'native/core/crates'));
  return names.sort();
}

/** @returns {Promise<{from: string, lockEntries: number}>} */
export async function setCoreVersion(version, root = DEFAULT_ROOT) {
  if (!STRICT.test(version)) throw new Error(`not a strict MAJOR.MINOR.PATCH version: ${version}`);
  const manifestPath = join(root, 'native/core/Cargo.toml');
  const lockPaths = CORE_VERSION_LOCKS.map((path) => join(root, path));
  const from = await workspaceVersion(manifestPath);

  const manifest = await readFile(manifestPath, 'utf8');
  const section = /(\[workspace\.package\][\s\S]*?^\s*version\s*=\s*")[^"]+(")/m;
  if (!section.test(manifest)) throw new Error(`no [workspace.package] version in ${manifestPath}`);
  await writeFile(manifestPath, manifest.replace(section, `$1${version}$2`));

  // A workspace crate has no `source` line; a registry crate that happens to carry the same version has one. Only the members
  // move: a path crate with a version of its own can carry the release's version too.
  const members = (await workspaceMembers(root)).map(escapeRegExp).join('|');
  // nosemgrep: javascript.lang.security.audit.detect-non-literal-regexp.detect-non-literal-regexp the names and the version are escaped with escapeRegExp
  const entry = new RegExp(
    `(\\[\\[package\\]\\]\\r?\\nname = "(?:${members})"\\r?\\nversion = ")${escapeRegExp(from)}("\\r?\\n)(?!source = )`,
    'g'
  );
  let lockEntries = 0;
  for (const lockPath of lockPaths) {
    const lock = (await readFile(lockPath, 'utf8')).replace(entry, (_, head, tail) => {
      lockEntries += 1;
      return `${head}${version}${tail}`;
    });
    await writeFile(lockPath, lock);
  }
  return { from, lockEntries };
}

if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) {
  try {
    const { from, lockEntries } = await setCoreVersion(process.argv[2] ?? '');
    console.log(`[set-core-version] ${from} -> ${process.argv[2]} (${lockEntries} Cargo.lock entries)`);
  } catch (error) {
    console.error(`[set-core-version] ${error.message}`);
    process.exitCode = 1;
  }
}
