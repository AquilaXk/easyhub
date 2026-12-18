import assert from 'node:assert/strict';
import test from 'node:test';

import { decideRerun } from './rerun-not-acquired.mjs';

const run = (overrides = {}) => ({
  id: 50321821221,
  name: 'Release Gate',
  path: '.github/workflows/release-gate.yml',
  status: 'completed',
  conclusion: 'failure',
  run_attempt: 1,
  event: 'push',
  head_branch: 'main',
  repository: { full_name: 'owner/repo' },
  head_repository: { full_name: 'owner/repo' },
  ...overrides,
});

const job = (id, name, conclusion) => ({
  id,
  name,
  status: 'completed',
  conclusion,
  check_run_url: `https://api.github.com/repos/owner/repo/check-runs/${id}`,
});

const NOT_ACQUIRED = {
  message: 'The job was not acquired by Runner of type hosted even after multiple attempts',
};

const cancelledLane = () => ({
  jobs: {
    jobs: [
      job(101, 'changes', 'success'),
      job(102, 'core-real (macos)', 'cancelled'),
      job(103, 'core-tests-macos', 'skipped'),
      job(104, 'complete', 'failure'),
    ],
  },
  annotations: { 102: [NOT_ACQUIRED] },
});

test('a runner-not-acquired cancellation on attempt 1 reruns the failed jobs once', () => {
  const { jobs, annotations } = cancelledLane();
  const decision = decideRerun({ run: run(), jobs, annotations });
  assert.equal(decision.rerun, true);
  assert.match(decision.reason, /core-real \(macos\)/);
  assert.match(decision.reason, /rerunning failed jobs once/);
});

test('attempt 2 is never rerun automatically', () => {
  const { jobs, annotations } = cancelledLane();
  const decision = decideRerun({ run: run({ run_attempt: 2 }), jobs, annotations });
  assert.equal(decision.rerun, false);
  assert.match(decision.reason, /attempt is 2, not 1/);
});

test('a cancelled job without the not-acquired annotation (concurrency supersede) does not trigger a rerun', () => {
  const { jobs } = cancelledLane();
  const decision = decideRerun({
    run: run(),
    jobs,
    annotations: { 102: [{ message: 'The operation was canceled.' }] },
  });
  assert.equal(decision.rerun, false);
  assert.match(decision.reason, /no "not acquired by Runner" annotation/);
});

test('a plain test failure without a cancelled not-acquired job does not trigger a rerun', () => {
  const jobs = {
    jobs: [job(201, 'changes', 'success'), job(202, 'core-tests (macos)', 'failure'), job(203, 'complete', 'failure')],
  };
  const decision = decideRerun({ run: run(), jobs, annotations: {} });
  assert.equal(decision.rerun, false);
  assert.match(decision.reason, /no job was cancelled/);
});

test('a successful run does not trigger a rerun', () => {
  const { jobs, annotations } = cancelledLane();
  const decision = decideRerun({ run: run({ conclusion: 'success' }), jobs, annotations });
  assert.equal(decision.rerun, false);
  assert.match(decision.reason, /concluded success, not failure/);
});

test('an independent real failure beside a not-acquired cancellation still reruns once: attempt 2 cannot loop', () => {
  const jobs = {
    jobs: [
      job(301, 'core-real (macos)', 'cancelled'),
      job(302, 'core-tests (macos)', 'failure'),
      job(303, 'complete', 'failure'),
    ],
  };
  const decision = decideRerun({ run: run(), jobs, annotations: { 301: [NOT_ACQUIRED] } });
  assert.equal(decision.rerun, true);
  assert.match(decision.reason, /failed: core-tests \(macos\), complete/);
});

test('the annotation must belong to a cancelled job, not another job', () => {
  const jobs = {
    jobs: [job(401, 'core-real (macos)', 'cancelled'), job(402, 'complete', 'failure')],
  };
  const decision = decideRerun({ run: run(), jobs, annotations: { 402: [NOT_ACQUIRED] } });
  assert.equal(decision.rerun, false);
});

test('a run from a fork, another branch, or a pull request is not rerun', () => {
  const { jobs, annotations } = cancelledLane();
  assert.equal(
    decideRerun({
      run: run({ head_repository: { full_name: 'fork/repo' } }),
      jobs,
      annotations,
    }).rerun,
    false
  );
  assert.equal(decideRerun({ run: run({ head_branch: 'feature' }), jobs, annotations }).rerun, false);
  assert.equal(decideRerun({ run: run({ event: 'pull_request' }), jobs, annotations }).rerun, false);
});

test('another workflow is not rerun', () => {
  const { jobs, annotations } = cancelledLane();
  const decision = decideRerun({
    run: run({ path: '.github/workflows/rerun-not-acquired.yml' }),
    jobs,
    annotations,
  });
  assert.equal(decision.rerun, false);
  assert.match(decision.reason, /not the Release Gate/);
});
