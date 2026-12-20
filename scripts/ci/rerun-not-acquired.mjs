#!/usr/bin/env node
// Decides whether a completed workflow run should have its failed jobs rerun once because a runner was never acquired.
//
// A run is rerun only when every guard holds:
//   - the run concluded failure on its first attempt (a rerun is never rerun again)
//   - it is a trusted main run (push, schedule, or workflow_dispatch on main) in the same repository (not a fork, not a pull request)
//   - it is the Release Gate workflow (the only workflow that runs the multi-system gate tiers)
//   - at least one job concluded cancelled and has an annotation saying its runner was not acquired
//     (a cancelled job without that annotation, such as one superseded by concurrency, does not count)
//
// Once those hold, all failed jobs are rerun, including any independent real failure. Rerunning failed jobs retries
// the cancelled lane and leaves the independent failure failed; the second attempt is never rerun automatically, so
// the cost is at most one retry and no failure can be hidden. Reconstructing the job dependency graph from the API is
// neither needed nor reliable.
//
// Usage:
//   node scripts/ci/rerun-not-acquired.mjs collect <run-id> <dir>   (writes run.json, jobs.json, annotations.json)
//   node scripts/ci/rerun-not-acquired.mjs decide <run.json> <jobs.json> <annotations.json>
// decide prints the decision and writes rerun=true|false to $GITHUB_OUTPUT when set.
import { execFileSync } from 'node:child_process';
import { appendFileSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { pathToFileURL } from 'node:url';

const NOT_ACQUIRED = /not acquired by Runner/i;
const ALLOWED_WORKFLOW_PATHS = new Set(['.github/workflows/release-gate.yml']);
const ALLOWED_EVENTS = new Set(['push', 'schedule', 'workflow_dispatch']);

const jobList = (jobs) => {
  if (Array.isArray(jobs)) return jobs.flatMap((entry) => (Array.isArray(entry?.jobs) ? entry.jobs : [entry]));
  return Array.isArray(jobs?.jobs) ? jobs.jobs : [];
};

const annotationMap = (annotations) => {
  if (!annotations || typeof annotations !== 'object') return new Map();
  if (Array.isArray(annotations))
    return new Map(annotations.map((entry) => [String(entry?.job_id ?? entry?.id), entry?.annotations ?? []]));
  return new Map(Object.entries(annotations));
};

const annotationsOf = (map, job) => {
  const value = map.get(String(job.id));
  if (Array.isArray(value)) return value;
  return Array.isArray(value?.annotations) ? value.annotations : [];
};

const isNotAcquired = (annotation) => {
  if (typeof annotation === 'string') return NOT_ACQUIRED.test(annotation);
  const text = [annotation?.title, annotation?.message].filter((part) => typeof part === 'string').join('\n');
  return NOT_ACQUIRED.test(text);
};

export function decideRerun({ run, jobs, annotations }) {
  if (!run || typeof run !== 'object') return { rerun: false, reason: 'no workflow run' };
  if (run.status !== undefined && run.status !== 'completed')
    return { rerun: false, reason: `run is ${run.status}, not completed` };
  if (run.conclusion !== 'failure')
    return { rerun: false, reason: `run concluded ${run.conclusion ?? 'unknown'}, not failure` };
  if (Number(run.run_attempt) !== 1)
    return { rerun: false, reason: `run attempt is ${run.run_attempt ?? 'unknown'}, not 1` };
  if (run.path && !ALLOWED_WORKFLOW_PATHS.has(run.path))
    return { rerun: false, reason: `workflow ${run.path} is not the Release Gate` };
  const base = run.repository?.full_name;
  const head = run.head_repository?.full_name;
  if (base && head && base !== head) return { rerun: false, reason: `run is from ${head}, not ${base}` };
  if (!ALLOWED_EVENTS.has(run.event) || run.head_branch !== 'main')
    return {
      rerun: false,
      reason: `run is ${run.event ?? 'unknown'} on ${run.head_branch ?? 'unknown'}, not a trusted main run (push, schedule, or workflow_dispatch)`,
    };

  const entries = jobList(jobs);
  const map = annotationMap(annotations);
  const cancelled = entries.filter((job) => job.conclusion === 'cancelled');
  const notAcquired = cancelled.filter((job) => annotationsOf(map, job).some(isNotAcquired));
  if (notAcquired.length === 0) {
    const detail = cancelled.length
      ? `cancelled job(s) ${cancelled.map((job) => job.name ?? job.id).join(', ')} have no "not acquired by Runner" annotation`
      : 'no job was cancelled';
    return { rerun: false, reason: detail };
  }
  const failed = entries.filter((job) => job.conclusion === 'failure').map((job) => job.name ?? String(job.id));
  return {
    rerun: true,
    reason:
      `attempt 1 failed; cancelled job(s) ${notAcquired.map((job) => job.name ?? job.id).join(', ')} ` +
      `were not acquired by a runner; rerunning failed jobs once` +
      (failed.length ? ` (failed: ${failed.join(', ')})` : ''),
  };
}

const gh = (...args) =>
  execFileSync('gh', ['api', ...args], {
    encoding: 'utf8',
    maxBuffer: 256 * 1024 * 1024,
    stdio: ['ignore', 'pipe', 'inherit'],
  });

function checkRunId(job) {
  const fromUrl = /\/check-runs\/(\d+)\/?$/.exec(job.check_run_url ?? '')?.[1];
  if (fromUrl) return fromUrl;
  return job.id == null ? null : String(job.id);
}

function readAnnotations(repo, job) {
  const checkRun = checkRunId(job);
  if (!checkRun) return [];
  try {
    const pages = JSON.parse(
      gh('--paginate', '--slurp', `repos/${repo}/check-runs/${checkRun}/annotations?per_page=100`)
    );
    return pages.flatMap((page) => (Array.isArray(page) ? page : []));
  } catch (error) {
    if (/\bHTTP 404\b/.test(String(error.stderr ?? ''))) return [];
    throw error;
  }
}

export function collectRun({ repo, runId, dir }) {
  if (!repo || !runId) throw new Error('collect needs GITHUB_REPOSITORY and a run id');
  const run = JSON.parse(gh(`repos/${repo}/actions/runs/${runId}`));
  const pages = JSON.parse(
    gh('--paginate', '--slurp', `repos/${repo}/actions/runs/${runId}/jobs?filter=latest&per_page=100`)
  );
  const jobs = pages.flatMap((page) => (Array.isArray(page?.jobs) ? page.jobs : []));
  const annotations = {};
  for (const job of jobs) {
    if (job.conclusion !== 'cancelled') continue;
    annotations[String(job.id)] = readAnnotations(repo, job);
  }
  mkdirSync(dir, { recursive: true });
  writeFileSync(join(dir, 'run.json'), `${JSON.stringify(run, null, 2)}\n`);
  writeFileSync(join(dir, 'jobs.json'), `${JSON.stringify({ jobs }, null, 2)}\n`);
  writeFileSync(join(dir, 'annotations.json'), `${JSON.stringify(annotations, null, 2)}\n`);
  return { run, jobs, annotations };
}

function usage() {
  console.error(
    'usage: rerun-not-acquired.mjs collect <run-id> <dir> | decide <run.json> <jobs.json> <annotations.json>'
  );
  process.exit(2);
}

if (process.argv[1] && pathToFileURL(process.argv[1]).href === import.meta.url) {
  const [command, ...args] = process.argv.slice(2);
  if (command === 'collect' && args.length === 2) {
    collectRun({ repo: process.env.GITHUB_REPOSITORY, runId: args[0], dir: args[1] });
  } else if (command === 'decide' && args.length === 3) {
    const read = (file) => JSON.parse(readFileSync(file, 'utf8'));
    const decision = decideRerun({ run: read(args[0]), jobs: read(args[1]), annotations: read(args[2]) });
    console.log(`[rerun-not-acquired] ${decision.rerun ? 'rerun' : 'skip'}: ${decision.reason}`);
    if (process.env.GITHUB_OUTPUT) appendFileSync(process.env.GITHUB_OUTPUT, `rerun=${decision.rerun}\n`);
  } else usage();
}
