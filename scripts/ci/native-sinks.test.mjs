import assert from 'node:assert/strict';
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';

import { componentPlan, runtimeWorkerRuns, voiceWorkerRuns, workerPlan } from './native-sinks.mjs';

const SHA = 'a'.repeat(40);

test('the runtime worker is called when its plan builds or recovers, not when it keeps the shipped runtime, and a forced deploy asks it to rebuild', () => {
  const asked = [];
  const planner = (mode) => (args, env) => {
    asked.push(env);
    return { tag: 'runtime-v0.1.0', mode, has_builds: String(mode === 'build'), refresh_commit: '' };
  };
  const tag = 'runtime-v0.1.0';
  assert.equal(runtimeWorkerRuns({ tag, sha: SHA, force: false }, planner('skip')), false);
  assert.equal(runtimeWorkerRuns({ tag, sha: SHA, force: false }, planner('build')), true);
  assert.equal(runtimeWorkerRuns({ tag, sha: SHA, force: false }, planner('recover')), true);
  assert.equal(runtimeWorkerRuns({ tag, sha: SHA, force: true }, planner('build')), true);
  // deploy.yml `runtime` passes force_rebuild: inputs.native == 'force' and refresh_manifest: false
  assert.deepEqual(asked.at(-1), { RELEASE_TAG: tag, RELEASE_REF: SHA, FORCE_REBUILD: 'true', REFRESH_MANIFEST: 'false' });
  assert.equal(asked[0].FORCE_REBUILD, 'false');
});

test('the voice runtime worker is called when its plan builds a release or hands a published manifest on, and only then', () => {
  const planner = (build, sync) => () => ({ tag: 'voice-runtime-v0.1.0', build_needed: build, sync_needed: sync });
  assert.equal(voiceWorkerRuns(planner('false', 'false')), false);
  assert.equal(voiceWorkerRuns(planner('true', 'true')), true);
  assert.equal(voiceWorkerRuns(planner('false', 'true')), true);
  // a plan that does not say there is nothing to do is not read as nothing to do
  assert.equal(voiceWorkerRuns(() => ({})), true);
});

test("a worker's plan is read from what it writes to GITHUB_OUTPUT, and a failed plan fails instead of reading as nothing to do", () => {
  const dir = mkdtempSync(join(tmpdir(), 'native-sinks-'));
  try {
    const writes = join(dir, 'writes.mjs');
    writeFileSync(
      writes,
      "import { appendFileSync } from 'node:fs';\nappendFileSync(process.env.GITHUB_OUTPUT, `mode=${process.env.MODE}\\nmatrix=[{\"k\":\"a=b\"}]\\n`);\n"
    );
    assert.deepEqual(workerPlan([writes], { MODE: 'skip' }), { mode: 'skip', matrix: '[{"k":"a=b"}]' });
    const fails = join(dir, 'fails.mjs');
    writeFileSync(fails, "import { appendFileSync } from 'node:fs';\nappendFileSync(process.env.GITHUB_OUTPUT, 'mode=skip\\n');\nprocess.exitCode = 1;\n");
    assert.throws(() => workerPlan([fails], {}), /failed: exit status 1/);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test('a native component whose version has no tag yet releases that version as it stands, and a tagged one that changed moves on', () => {
  const plan = (input) => componentPlan({ manifestVersion: '0.1.0', cargoVersion: '0.1.0', tagMade: true, changed: false, ...input });
  // The first release: no graph-v0.1.0 tag, so its sources count as changed. It builds 0.1.0 and does not bump it to 0.1.1.
  assert.deepEqual(plan({ mode: 'auto', tagMade: false, changed: true }), { build: true, bump: false });
  assert.deepEqual(plan({ mode: 'force', tagMade: false, changed: true }), { build: true, bump: false });
  assert.deepEqual(plan({ mode: 'skip', tagMade: false, changed: true }), { build: false, bump: false });
  // Released at 0.1.0: unchanged sources build nothing, changed ones move to the next patch, a forced deploy rebuilds into it.
  assert.deepEqual(plan({ mode: 'auto' }), { build: false, bump: false });
  assert.deepEqual(plan({ mode: 'auto', changed: true }), { build: true, bump: true });
  assert.deepEqual(plan({ mode: 'force' }), { build: true, bump: true });
  // A version already raised by hand beyond the manifest's is built as written, with or without the manifest's tag.
  assert.deepEqual(plan({ mode: 'auto', cargoVersion: '0.2.0' }), { build: true, bump: false });
  assert.deepEqual(plan({ mode: 'auto', cargoVersion: '0.2.0', tagMade: false, changed: true }), { build: true, bump: false });
});
