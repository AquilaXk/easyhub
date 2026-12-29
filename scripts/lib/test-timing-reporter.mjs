import { mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { dirname, relative } from 'node:path';

export const DEFAULT_SLOW_THRESHOLD_MS = 10_000;
export const DEFAULT_REGRESSION_MIN_RATIO = 1.5;
export const DEFAULT_REGRESSION_MIN_DELTA_MS = 200;
export const TIMING_REGRESSION_TAG = '[timing-regressions]';

const TOP = 8;

function positiveNumber(value, fallback) {
  const parsed = Number(value);
  return Number.isFinite(parsed) && parsed > 0 ? parsed : fallback;
}

/** Identifies test files that regressed noticeably compared against a baseline
 *  `{ [file]: ms }` map (compatible with `easyhub-gate-timings.json`). */
export function computeTimingRegressions(
  entries,
  baseline,
  { minRatio = DEFAULT_REGRESSION_MIN_RATIO, minDeltaMs = DEFAULT_REGRESSION_MIN_DELTA_MS } = {}
) {
  if (!baseline || typeof baseline !== 'object') return [];
  const regressions = [];
  for (const entry of entries) {
    const baseMs = Number(baseline[entry.file]);
    if (!Number.isFinite(baseMs) || baseMs <= 0) continue;
    const deltaMs = entry.ms - baseMs;
    const ratio = entry.ms / baseMs;
    if (deltaMs >= minDeltaMs && ratio >= minRatio) {
      regressions.push({
        file: entry.file,
        currentMs: Math.round(entry.ms),
        baselineMs: Math.round(baseMs),
        deltaMs: Math.round(deltaMs),
        ratio,
      });
    }
  }
  regressions.sort((a, b) => b.deltaMs - a.deltaMs);
  return regressions;
}

/** Formats the slowest-files summary, wall-clock elapsed time, slow-lane hint,
 *  and optional timing regression report. */
export function formatTimingSummary(
  entries,
  {
    elapsedMs = null,
    slowThresholdMs = DEFAULT_SLOW_THRESHOLD_MS,
    baseline = null,
    top = TOP,
    minRegressionRatio = DEFAULT_REGRESSION_MIN_RATIO,
    minRegressionDeltaMs = DEFAULT_REGRESSION_MIN_DELTA_MS,
  } = {}
) {
  if (!entries.length) return '';
  const files = [...entries].sort((a, b) => b.ms - a.ms);
  const total = files.reduce((sum, entry) => sum + entry.ms, 0);
  const elapsedPart = Number.isFinite(elapsedMs) && elapsedMs >= 0 ? `, ${(elapsedMs / 1000).toFixed(1)}s elapsed` : '';
  const lines = [
    '',
    `slowest files (${files.length} files, ${(total / 1000).toFixed(1)}s file-time${elapsedPart}):`,
    ...files
      .slice(0, top)
      .map(
        (entry) => `  ${String(Math.round(entry.ms)).padStart(7)}ms  ${entry.file}${entry.failed ? '  (failed)' : ''}`
      ),
  ];
  const slow = files.filter((entry) => entry.ms >= slowThresholdMs && !/\.(?:slow|live)\.test\.mjs$/.test(entry.file));
  if (slow.length) {
    lines.push(
      `  ${slow.length} file(s) over ${slowThresholdMs / 1000}s in the default lane; rename to *.slow.test.mjs to move them out.`
    );
  }
  const regressions = computeTimingRegressions(files, baseline, {
    minRatio: minRegressionRatio,
    minDeltaMs: minRegressionDeltaMs,
  });
  if (regressions.length) {
    lines.push(
      `${TIMING_REGRESSION_TAG} ${regressions.length} file(s) slower than baseline (>=${minRegressionRatio}x and +${minRegressionDeltaMs}ms):`
    );
    for (const item of regressions.slice(0, top)) {
      lines.push(
        `${TIMING_REGRESSION_TAG}   +${item.deltaMs}ms (${item.ratio.toFixed(2)}x)  ${item.baselineMs}ms -> ${item.currentMs}ms  ${item.file}`
      );
    }
  }
  return `${lines.join('\n')}\n`;
}

function readTimingBaseline(path) {
  if (!path) return null;
  try {
    const parsed = JSON.parse(readFileSync(path, 'utf8'));
    return parsed && typeof parsed === 'object' ? parsed : null;
  } catch {
    return null;
  }
}

function saveTimingSnapshot(path, entries) {
  if (!path || !entries.length) return;
  try {
    const existing = readTimingBaseline(path) ?? {};
    const merged = { ...existing };
    for (const entry of entries) merged[entry.file] = Math.round(entry.ms);
    mkdirSync(dirname(path), { recursive: true });
    writeFileSync(path, `${JSON.stringify(merged, null, 2)}\n`);
  } catch {
    // Timing snapshot persistence is best-effort DX tooling; never fail a test run on it.
  }
}

// Each test file runs in its own process; its top-level tests arrive as
// nesting-0 events tagged with the file, so a file's time is the sum of its
// top-level test durations (module load excluded).
export default async function* timingReporter(source, options = {}) {
  const startedAt = positiveNumber(
    process.env.EASYHUB_TEST_RUN_STARTED_MS,
    positiveNumber(options.startedAt, Date.now())
  );
  const byFile = new Map();
  for await (const event of source) {
    if (event.type !== 'test:pass' && event.type !== 'test:fail') continue;
    if (event.data.nesting !== 0 || !event.data.file) continue;
    const file = relative(process.cwd(), String(event.data.file)).replaceAll('\\', '/');
    const entry = byFile.get(file) ?? { file, ms: 0, failed: false };
    entry.ms += Number(event.data.details?.duration_ms) || 0;
    entry.failed ||= event.type === 'test:fail';
    byFile.set(file, entry);
  }
  const files = [...byFile.values()];
  if (files.length === 0) return;
  const elapsedMs = Math.max(0, Date.now() - startedAt);
  const slowThresholdMs = positiveNumber(process.env.EASYHUB_TEST_SLOW_THRESHOLD_MS, DEFAULT_SLOW_THRESHOLD_MS);
  const baseline = readTimingBaseline(process.env.EASYHUB_TEST_TIMINGS_BASELINE);
  saveTimingSnapshot(process.env.EASYHUB_TEST_SAVE_TIMINGS, files);
  yield formatTimingSummary(files, { elapsedMs, slowThresholdMs, baseline });
}
