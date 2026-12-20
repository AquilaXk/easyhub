import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';

import { parse } from 'yaml';

import { auditDirectory, classifySignatureAudit } from './check-npm-signatures.mjs';

test('status 0 passes signature audit', () => {
  const result = classifySignatureAudit({ status: 0, stdout: 'audited 12 packages in 1s', stderr: '' });
  assert.equal(result.outcome, 'pass');
});

test('upstream EMISSINGSIGNATUREKEY downgrades to non-blocking warning', () => {
  const withKey = [
    'npm error code EMISSINGSIGNATUREKEY',
    'npm error example-pkg@1.0.0 has a registry signature with keyid: SHA256:abc123 but no corresponding public key can be found',
  ].join('\n');
  const result = classifySignatureAudit({ status: 1, stdout: '', stderr: withKey });
  assert.equal(result.outcome, 'warn');
  assert.match(result.reason, /EMISSINGSIGNATUREKEY/);
  assert.match(result.reason, /SHA256:abc123/);

  const withoutKey = [
    'npm error code EMISSINGSIGNATUREKEY',
    'npm error example-pkg@1.0.0 has attestations but no corresponding public key(s) can be found',
  ].join('\n');
  const noKeyResult = classifySignatureAudit({ status: 1, stdout: '', stderr: withoutKey });
  assert.equal(noKeyResult.outcome, 'warn');
  assert.match(noKeyResult.reason, /EMISSINGSIGNATUREKEY\)$/);
});

test('tampered signatures, invalid attestations, ANSI-colored failures, and missing signatures fail closed', () => {
  for (const sample of [
    {
      stdout: '1 package has an invalid registry signature:\nfoo@1.0.0\nSomeone might have tampered with this package!',
      stderr: '',
    },
    { stdout: '', stderr: 'npm error code EINTEGRITYSIGNATURE' },
    { stdout: '', stderr: 'npm error code EATTESTATIONVERIFY' },
    { stdout: '', stderr: 'npm error code EATTESTATIONSUBJECT' },
    { stdout: '', stderr: 'npm error code EEXPIREDSIGNATUREKEY' },
    { stdout: '', stderr: 'npm error code EMANIFESTMISMATCH' },
    { stdout: '', stderr: 'npm error code EINTEGRITY' },
    { stdout: '1 package has an invalid attestation:\nfoo@1.0.0', stderr: '' },
    { stdout: '2 packages have missing registry signatures but the registry is providing signing keys:', stderr: '' },
    // Mixed error: genuine invalid signature or pacote security error beside EMISSINGSIGNATUREKEY still fails closed.
    { stdout: '1 package has an invalid registry signature', stderr: 'npm error code EMISSINGSIGNATUREKEY' },
    {
      stdout: '1 package has an \x1b[91minvalid\x1b[39m registry signature:',
      stderr: 'npm error code EMISSINGSIGNATUREKEY',
    },
    {
      stdout: '1 package has a \x1b[91mmissing\x1b[39m registry signature but the registry is providing signing keys:',
      stderr: 'npm error code EMISSINGSIGNATUREKEY',
    },
    {
      stdout: '',
      stderr: 'npm error code EEXPIREDSIGNATUREKEY\nnpm error code EMISSINGSIGNATUREKEY',
    },
    {
      stdout: '',
      stderr: 'npm error code EATTESTATIONSUBJECT\nnpm error code EMISSINGSIGNATUREKEY',
    },
    // Signal termination fails closed even if stderr mentioned EMISSINGSIGNATUREKEY.
    { status: null, signal: 'SIGKILL', stdout: '', stderr: 'npm error code EMISSINGSIGNATUREKEY' },
    // Bare EMISSINGSIGNATUREKEY in stdout alone without npm stderr error fails closed.
    { stdout: 'EMISSINGSIGNATUREKEY', stderr: '' },
  ]) {
    const result = classifySignatureAudit({ status: 1, ...sample });
    assert.equal(result.outcome, 'fail', JSON.stringify(sample));
  }
});

test('unknown non-zero errors fail closed', () => {
  assert.equal(classifySignatureAudit({ status: 1, stdout: '', stderr: '' }).outcome, 'fail');
  assert.equal(classifySignatureAudit({ status: 1, stdout: '', stderr: 'npm error code ENOTFOUND' }).outcome, 'fail');
});

test('auditDirectory fails closed when npm ci fails and does not invoke audit signatures', () => {
  const calls = [];
  const errors = [];
  const result = auditDirectory('apps/relay', {
    exec: (cmd, args) => {
      calls.push([cmd, ...args]);
      return { status: 1, stdout: '', stderr: 'npm error code EUSAGE' };
    },
    log: () => {},
    warn: () => {},
    error: (msg) => errors.push(msg),
  });
  assert.equal(result.outcome, 'fail');
  assert.equal(calls.length, 1);
  assert.equal(calls[0][1], 'ci');
  assert.ok(errors.some((line) => /::error::npm ci failed in apps\/relay/.test(line)));
});

test('auditDirectory warns without failing on EMISSINGSIGNATUREKEY after clean npm ci', () => {
  const warnings = [];
  const errors = [];
  let step = 0;
  const result = auditDirectory('apps/relay', {
    exec: () => {
      step += 1;
      if (step === 1) return { status: 0, stdout: '', stderr: '' };
      return {
        status: 1,
        stdout: '',
        stderr: 'npm error code EMISSINGSIGNATUREKEY\nkeyid: SHA256:deadbeef',
      };
    },
    log: () => {},
    warn: (msg) => warnings.push(msg),
    error: (msg) => errors.push(msg),
  });
  assert.equal(result.outcome, 'warn');
  assert.equal(errors.length, 0);
  assert.ok(warnings.some((line) => /::warning::npm audit signatures skipped for apps\/relay/.test(line)));
});

test('dependency-audit.yml filters PR/push by dependency paths, runs daily, keeps vulnerability/cargo gates, and pins actions', () => {
  const workflow = parse(
    readFileSync(new URL('../../.github/workflows/dependency-audit.yml', import.meta.url), 'utf8')
  );
  for (const event of ['pull_request', 'push']) {
    const paths = workflow.on[event]?.paths ?? [];
    for (const required of [
      '**/package.json',
      '**/package-lock.json',
      '**/Cargo.lock',
      '**/Cargo.toml',
      '.github/workflows/dependency-audit.yml',
      'scripts/ci/check-npm-signatures.mjs',
    ]) {
      assert.ok(paths.includes(required), `${event} paths must include ${required}`);
    }
  }
  assert.ok(Array.isArray(workflow.on.schedule) && workflow.on.schedule.length >= 1, 'schedule trigger exists');
  assert.match(workflow.on.schedule[0].cron, /^\d+ \d+ \* \* \*$/, 'dependency-audit runs daily');

  const auditSteps = workflow.jobs.audit.steps;
  assert.ok(
    auditSteps.some((s) => /npm audit .*--audit-level=high/.test(s.run ?? '') && !s['continue-on-error']),
    'npm vulnerability audit stays blocking'
  );
  assert.ok(
    auditSteps.some((s) => /lockfile-lint/.test(s.run ?? '') && !s['continue-on-error']),
    'lockfile-lint stays blocking'
  );
  assert.ok(
    auditSteps.some(
      (s) => /node scripts\/ci\/check-npm-signatures\.mjs\b/.test(s.run ?? '') && !s['continue-on-error']
    ),
    'npm signature audit uses check-npm-signatures.mjs'
  );

  const policySteps = workflow.jobs.policy.steps;
  assert.ok(
    policySteps.some((s) => /cargo deny\b/.test(s.run ?? '')),
    'cargo-deny stays enabled'
  );
  assert.ok(
    policySteps.some((s) => /cargo machete\b/.test(s.run ?? '')),
    'cargo-machete stays enabled'
  );

  for (const [name, job] of Object.entries(workflow.jobs)) {
    assert.ok(Number.isFinite(job['timeout-minutes']) && job['timeout-minutes'] > 0, `${name} has timeout`);
    for (const step of job.steps ?? []) {
      if (step.uses && !step.uses.startsWith('./')) {
        assert.match(step.uses, /@[0-9a-f]{40}\b/, `${name}: ${step.uses} must be SHA-pinned`);
      }
    }
  }
});
