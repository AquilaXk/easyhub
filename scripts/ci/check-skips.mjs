#!/usr/bin/env node
//   node scripts/ci/check-skips.mjs receipts [--strict] [--allow-platform <os>]... <receipt.json>...
//   node scripts/ci/check-skips.mjs matches <list.json>             exit 0 when the nextest list has a test that matches its filter
import { readFileSync } from 'node:fs';
import { fileURLToPath, pathToFileURL } from 'node:url';

import { OS_OF, allows, loadExceptions } from './coverage/exceptions.mjs';
import { loadPlan } from './coverage/plan.mjs';
import { readReceipts, receiptProblems } from './receipt.mjs';

const observedOf = (record, platform, slot) => ({
  id: record.id,
  platform,
  slot,
  kind:
    record.status === 'ignored' ? 'ignored' : record.status === 'todo' || record.status === 'xfail' ? 'todo' : 'skip',
  reasonCode: record.reasonCode ?? 'uncoded',
  reasonText: record.reasonText ?? '',
});

/** The problems of a set of receipts: each is intact, none shares an invocation id, every skip has an exact exception. */
export function receiptsProblems(
  paths,
  exceptions,
  platform = process.platform,
  { strict = false, allowPlatforms = null } = {}
) {
  const problems = [];
  const ids = new Map();
  const os = OS_OF[platform] ?? platform;
  const allowedOses =
    Array.isArray(allowPlatforms) && allowPlatforms.length > 0
      ? [...new Set(allowPlatforms.map((entry) => OS_OF[entry] ?? entry))]
      : [os];
  for (const { path, receipt, problem } of readReceipts(paths)) {
    if (problem) {
      problems.push(`${path}: ${problem}`);
      continue;
    }
    for (const text of receiptProblems(receipt)) problems.push(`${path}: the receipt ${text}`);
    if (receipt.id) {
      if (ids.has(receipt.id))
        problems.push(
          `${path}: the receipt id ${receipt.id} is also the id of ${ids.get(receipt.id)}: a receipt is not reused`
        );
      else ids.set(receipt.id, path);
    }
    if (receipt.platform && receipt.platform !== platform)
      problems.push(`${path}: the receipt is from ${receipt.platform}, this check runs on ${platform}`);
    for (const record of receipt.records ?? []) {
      if (record.status === 'fail' || record.status === 'cancelled')
        problems.push(`${path}: ${JSON.stringify(record.id)} ${record.status}`);
      if (record.status === 'pass') continue;
      if (record.status === 'fail' || record.status === 'cancelled') continue;
      const where = `${path}: ${record.kind} ${JSON.stringify(record.id)} ${record.status}${record.reasonText ? ` (${record.reasonText})` : ''}`;
      if (strict) problems.push(`${where} where no skip is accepted`);
      else if (record.kind === 'suite')
        problems.push(`${where}: a skipped suite has no reviewed exception: skip its cases, not the suite`);
      else if (
        !exceptions.exceptions.some((tuple) =>
          allowedOses.some((candidateOs) => allows(tuple, observedOf(record, candidateOs, receipt.envelope?.slot)))
        )
      )
        problems.push(`${where} on ${os} has no reviewed exception`);
    }
  }
  return problems;
}

/** The number of tests of a nextest list that match its filter. */
export function matchingTests(list) {
  if (!list || typeof list['rust-suites'] !== 'object') throw new Error('not a nextest list: no "rust-suites"');
  let count = 0;
  for (const suite of Object.values(list['rust-suites']))
    for (const test of Object.values(suite.testcases ?? {})) if (test['filter-match']?.status === 'matches') count += 1;
  return count;
}

if (process.argv[1] && fileURLToPath(import.meta.url) === fileURLToPath(pathToFileURL(process.argv[1]))) {
  const rawArgs = process.argv.slice(2);
  let strict = false;
  const allowPlatforms = [];
  const positional = [];
  for (let index = 0; index < rawArgs.length; index += 1) {
    const arg = rawArgs[index];
    if (arg === '--strict') {
      strict = true;
    } else if (arg === '--allow-platform') {
      const value = rawArgs[++index];
      if (!value) {
        console.error('usage: --allow-platform requires an OS name (linux, macos, windows)');
        process.exit(2);
      }
      allowPlatforms.push(value);
    } else if (arg.startsWith('--allow-platform=')) {
      const value = arg.slice('--allow-platform='.length);
      if (!value) {
        console.error('usage: --allow-platform requires an OS name (linux, macos, windows)');
        process.exit(2);
      }
      allowPlatforms.push(value);
    } else {
      positional.push(arg);
    }
  }
  const [mode, file, ...rest] = positional;
  if (mode === 'matches' && file) process.exit(matchingTests(JSON.parse(readFileSync(file, 'utf8'))) > 0 ? 0 : 1);
  if (mode !== 'receipts' || !file) {
    console.error(
      'usage: check-skips.mjs receipts [--strict] [--allow-platform <os>]... <receipt.json>... | matches <list.json>'
    );
    process.exit(2);
  }
  const problems = receiptsProblems([file, ...rest], loadExceptions(loadPlan()), process.platform, {
    strict,
    allowPlatforms: allowPlatforms.length > 0 ? allowPlatforms : null,
  });
  for (const problem of problems) console.error(problem);
  if (problems.length) {
    console.error(
      `${problems.length} problem(s): a missing or damaged receipt, or a skip with no exact reviewed exception (scripts/ci/coverage/exceptions.json; docs/testing.md)`
    );
    process.exit(1);
  }
  console.log('check-skips receipts: ok');
}
