#!/usr/bin/env node
//   node scripts/ci/drop-suppressed-sarif.mjs <report.sarif>
// Semgrep writes a result silenced by a `nosemgrep` comment into its SARIF with a `suppressions` entry and still exits 0
// for it. GitHub code scanning ignores that field and opens an alert, so every reviewed suppression would show up as an
// open finding. This removes the suppressed results in place, before the upload, and leaves every other result untouched.
import { readFileSync, writeFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';

/** A copy of the SARIF log without the results that carry a nonempty `suppressions` array, and the number dropped. */
export function dropSuppressed(log) {
  let dropped = 0;
  const runs = (log.runs ?? []).map((run) => {
    if (!Array.isArray(run.results)) return run;
    const results = run.results.filter((result) => {
      const suppressed = Array.isArray(result.suppressions) && result.suppressions.length > 0;
      if (suppressed) dropped += 1;
      return !suppressed;
    });
    return { ...run, results };
  });
  return { log: { ...log, runs }, dropped };
}

function main(argv) {
  const [path, ...rest] = argv;
  if (!path || rest.length > 0) {
    console.error('usage: drop-suppressed-sarif.mjs <report.sarif>');
    return 2;
  }
  const { log, dropped } = dropSuppressed(JSON.parse(readFileSync(path, 'utf8')));
  writeFileSync(path, JSON.stringify(log));
  const kept = log.runs.reduce((sum, run) => sum + (run.results?.length ?? 0), 0);
  console.log(`${path}: dropped ${dropped} suppressed result(s), kept ${kept}`);
  return 0;
}

if (process.argv[1] === fileURLToPath(import.meta.url)) process.exitCode = main(process.argv.slice(2));
