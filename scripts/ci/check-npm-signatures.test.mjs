import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';

import { parse as parseJs } from 'acorn';
import { parse } from 'yaml';

import {
  auditDirectory,
  buildSpawnInvocation,
  classifySignatureAudit,
  defaultExec,
  NPM_AUDIT_SIGNATURES_ARGS,
  NPM_CI_ARGS,
  resolveNpmCommand,
} from './check-npm-signatures.mjs';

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

test('resolveNpmCommand builds fixed argv without shell on posix platforms', () => {
  for (const platform of ['linux', 'darwin']) {
    const install = resolveNpmCommand(NPM_CI_ARGS, {
      platform,
      env: { npm_execpath: '/usr/local/lib/node_modules/npm/bin/npm-cli.js', PATH: '/usr/bin' },
      execPath: '/usr/local/bin/node',
      exists: () => true,
    });
    assert.deepEqual(install, {
      command: 'npm',
      args: ['ci', '--omit=dev', '--ignore-scripts', '--silent'],
    });

    const audit = resolveNpmCommand(NPM_AUDIT_SIGNATURES_ARGS, { platform });
    assert.deepEqual(audit, {
      command: 'npm',
      args: ['audit', 'signatures', '--omit=dev'],
    });

    install.args.push('--mutated');
    assert.deepEqual(NPM_CI_ARGS, ['ci', '--omit=dev', '--ignore-scripts', '--silent']);
  }
});

test('resolveNpmCommand on win32 resolves npm-cli.js via node, npm.exe on PATH, or npm.cmd fallback', () => {
  const nodeExe = 'C:\\Program Files\\nodejs\\node.exe';
  const envCli = 'C:\\Program Files\\nodejs\\node_modules\\npm\\bin\\npm-cli.js';
  const bundledCli = 'C:\\Program Files\\nodejs\\node_modules\\npm\\bin\\npm-cli.js';
  const customPrefixCli = 'C:\\Users\\ci\\AppData\\Roaming\\npm\\node_modules\\npm\\bin\\npm-cli.js';
  const shimExe = 'C:\\Users\\ci\\AppData\\Local\\npm-shims\\bin\\npm.exe';

  // 1. Valid absolute npm_execpath pointing to npm-cli.js.
  const fromEnv = resolveNpmCommand(NPM_AUDIT_SIGNATURES_ARGS, {
    platform: 'win32',
    execPath: nodeExe,
    env: { npm_execpath: envCli },
    exists: (p) => p === envCli,
  });
  assert.deepEqual(fromEnv, {
    command: nodeExe,
    args: [envCli, 'audit', 'signatures', '--omit=dev'],
  });

  // 2. Relative, drive-relative, non-npm, or missing npm_execpath is ignored; falls through to bundled npm-cli.js.
  for (const badEnvCli of [
    'npm-cli.js',
    '\\node_modules\\npm\\bin\\npm-cli.js',
    '/usr/lib/node_modules/npm/bin/npm-cli.js',
    'C:\\tools\\other-pm\\bin\\other-pm.js',
    'C:\\Program Files\\nodejs\\npm.cmd',
    'C:\\missing\\npm-cli.js',
  ]) {
    const fromBundled = resolveNpmCommand(NPM_CI_ARGS, {
      platform: 'win32',
      execPath: nodeExe,
      env: { npm_execpath: badEnvCli },
      exists: (p) => p === bundledCli,
    });
    assert.deepEqual(
      fromBundled,
      { command: nodeExe, args: [bundledCli, 'ci', '--omit=dev', '--ignore-scripts', '--silent'] },
      `bad npm_execpath ${badEnvCli} must be ignored`
    );
  }

  // 3. Quoted absolute PATH/Path entry with npm-cli.js; relative PATH entries are ignored.
  const fromPathCli = resolveNpmCommand(NPM_AUDIT_SIGNATURES_ARGS, {
    platform: 'win32',
    execPath: nodeExe,
    env: { Path: `.;relative\\bin;"C:\\Users\\ci\\AppData\\Roaming\\npm"` },
    exists: (p) => p === customPrefixCli || p === 'relative\\bin\\node_modules\\npm\\bin\\npm-cli.js',
  });
  assert.deepEqual(fromPathCli, {
    command: nodeExe,
    args: [customPrefixCli, 'audit', 'signatures', '--omit=dev'],
  });

  // 4. Native npm.exe on PATH when npm-cli.js is absent.
  const fromPathExe = resolveNpmCommand(NPM_CI_ARGS, {
    platform: 'win32',
    execPath: nodeExe,
    env: { PATH: 'C:\\Users\\ci\\AppData\\Local\\npm-shims\\bin' },
    exists: (p) => p === shimExe,
  });
  assert.deepEqual(fromPathExe, {
    command: shimExe,
    args: ['ci', '--omit=dev', '--ignore-scripts', '--silent'],
  });

  // 5. Fallback to npm.cmd when neither npm-cli.js nor npm.exe is present (still spawned with shell: false).
  const fallback = resolveNpmCommand(NPM_CI_ARGS, {
    platform: 'win32',
    execPath: nodeExe,
    env: { PATH: 'C:\\Windows\\System32' },
    exists: () => false,
  });
  assert.deepEqual(fallback, {
    command: 'npm.cmd',
    args: ['ci', '--omit=dev', '--ignore-scripts', '--silent'],
  });
});

test('buildSpawnInvocation and defaultExec disable shell on both posix and win32 without command interpolation', () => {
  const trickyDir = 'C:\\work\\repo & calc.exe';
  const winNode = 'C:\\Program Files\\nodejs\\node.exe';
  const winCli = 'C:\\Program Files\\nodejs\\node_modules\\npm\\bin\\npm-cli.js';

  const posixSpec = buildSpawnInvocation('npm', NPM_CI_ARGS, '/tmp/dir with spaces', {
    platform: 'linux',
    env: { EXISTING: '1' },
  });
  assert.equal(posixSpec.command, 'npm');
  assert.deepEqual(posixSpec.args, ['ci', '--omit=dev', '--ignore-scripts', '--silent']);
  assert.equal(posixSpec.options.shell, false);
  assert.equal(posixSpec.options.windowsHide, true);
  assert.equal(posixSpec.options.cwd, '/tmp/dir with spaces');
  assert.equal(posixSpec.options.env.EXISTING, '1');
  assert.equal(posixSpec.options.env.NO_COLOR, '1');
  assert.equal(posixSpec.options.env.FORCE_COLOR, '0');

  const recorded = [];
  const winResult = defaultExec('npm', NPM_AUDIT_SIGNATURES_ARGS, trickyDir, {
    platform: 'win32',
    execPath: winNode,
    env: { CUSTOM: 'ok' },
    exists: (p) => p === winCli,
    spawn: (cmd, args, opts) => {
      recorded.push({ cmd, args, opts });
      return { status: 0, stdout: 'verified\n', stderr: '' };
    },
  });
  assert.equal(winResult.status, 0);
  assert.equal(winResult.signal, null);
  assert.equal(winResult.stdout, 'verified\n');
  assert.equal(recorded.length, 1);
  assert.equal(recorded[0].cmd, winNode);
  assert.deepEqual(recorded[0].args, [winCli, 'audit', 'signatures', '--omit=dev']);
  assert.equal(recorded[0].opts.shell, false);
  assert.equal(recorded[0].opts.windowsHide, true);
  assert.equal(recorded[0].opts.cwd, trickyDir);
  assert.equal(recorded[0].opts.env.CUSTOM, 'ok');
  assert.equal(recorded[0].opts.env.NO_COLOR, '1');
  assert.equal(recorded[0].opts.env.FORCE_COLOR, '0');
});

test('auditDirectory with defaultExec runs shell-free commands and preserves EMISSINGSIGNATUREKEY handling', () => {
  const seen = [];
  const warnings = [];
  const errors = [];
  const winNode = 'C:\\Program Files\\nodejs\\node.exe';
  const winCli = 'C:\\Program Files\\nodejs\\node_modules\\npm\\bin\\npm-cli.js';
  const exec = (cmd, args, cwd) =>
    defaultExec(cmd, args, cwd, {
      platform: 'win32',
      execPath: winNode,
      env: {},
      exists: (p) => p === winCli,
      spawn: (spawnCmd, spawnArgs, opts) => {
        seen.push({ spawnCmd, spawnArgs, shell: opts.shell, cwd: opts.cwd });
        if (seen.length === 1) return { status: 0, stdout: '', stderr: '' };
        return {
          status: 1,
          stdout: '',
          stderr: 'npm error code EMISSINGSIGNATUREKEY\nkeyid: SHA256:feedface',
        };
      },
    });

  const verdict = auditDirectory('apps/desktop', {
    exec,
    log: () => {},
    warn: (msg) => warnings.push(msg),
    error: (msg) => errors.push(msg),
  });
  assert.equal(verdict.outcome, 'warn');
  assert.equal(errors.length, 0);
  assert.equal(warnings.length, 1);
  assert.equal(seen.length, 2);
  for (const call of seen) {
    assert.equal(call.spawnCmd, winNode);
    assert.equal(call.shell, false);
    assert.equal(call.cwd, 'apps/desktop');
  }
  assert.deepEqual(seen[0].spawnArgs, [winCli, 'ci', '--omit=dev', '--ignore-scripts', '--silent']);
  assert.deepEqual(seen[1].spawnArgs, [winCli, 'audit', 'signatures', '--omit=dev']);
});

test('check-npm-signatures.mjs never enables shell execution or suppresses spawn-shell-true', () => {
  const source = readFileSync(new URL('./check-npm-signatures.mjs', import.meta.url), 'utf8');
  assert.doesNotMatch(source, /nosemgrep[^\n]*spawn-shell-true/, 'must fix spawn-shell-true instead of suppressing it');

  const ast = parseJs(source, { ecmaVersion: 'latest', sourceType: 'module' });
  const shellSpawners = new Set(['exec', 'execSync']);
  const directSpawners = new Set(['spawn', 'spawnSync', 'execFile', 'execFileSync']);
  let spawnSyncCallCount = 0;

  const visit = (node) => {
    if (!node || typeof node !== 'object') return;
    if (node.type === 'ImportDeclaration' && node.source?.value === 'node:child_process') {
      for (const spec of node.specifiers) {
        if (spec.type === 'ImportSpecifier') {
          assert.ok(!shellSpawners.has(spec.imported.name), `disallowed shell import: ${spec.imported.name}`);
        }
      }
    }
    if (node.type === 'Property') {
      const keyName =
        node.key.type === 'Identifier' ? node.key.name : node.key.type === 'Literal' ? String(node.key.value) : null;
      if (keyName === 'shell') {
        assert.ok(
          !node.computed && node.value.type === 'Literal' && node.value.value === false,
          'every shell option in check-npm-signatures.mjs must be literal false'
        );
      }
    }
    if (node.type === 'CallExpression' && node.callee.type === 'Identifier' && directSpawners.has(node.callee.name)) {
      spawnSyncCallCount += 1;
      const optionsArg = node.arguments[2];
      assert.equal(optionsArg?.type, 'ObjectExpression', `${node.callee.name} must pass an inline options object`);
      const shellProp = optionsArg.properties.find(
        (prop) =>
          prop.type === 'Property' &&
          !prop.computed &&
          ((prop.key.type === 'Identifier' && prop.key.name === 'shell') ||
            (prop.key.type === 'Literal' && prop.key.value === 'shell'))
      );
      assert.ok(
        shellProp && shellProp.value.type === 'Literal' && shellProp.value.value === false,
        `${node.callee.name} options must explicitly set shell: false`
      );
    }
    for (const value of Object.values(node)) {
      if (Array.isArray(value)) {
        for (const item of value) visit(item);
      } else if (value && typeof value.type === 'string') {
        visit(value);
      }
    }
  };

  visit(ast);
  assert.ok(spawnSyncCallCount >= 1, 'expected at least one direct spawnSync call to verify');
});
