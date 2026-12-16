import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { existsSync, mkdtempSync, readFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';
import { fileURLToPath } from 'node:url';

import { parse } from 'yaml';

import { WINDOWS_SIGNING_SECRETS, classifyWindowsSigning, isCertificateProfileEku } from './windows-signing.mjs';

const ROOT = fileURLToPath(new URL('../../', import.meta.url));
const read = (path) => readFileSync(join(ROOT, path), 'utf8');
const load = (name) => parse(read(`.github/workflows/${name}`));
const SCRIPT = fileURLToPath(new URL('./windows-signing.mjs', import.meta.url));

const SIGNED = {
  AZURE_TENANT_ID: 'tenant-id',
  AZURE_CLIENT_ID: 'client-id',
  AZURE_CLIENT_SECRET: 'client-secret',
  AZURE_SIGNING_ENDPOINT: 'https://example.invalid',
  AZURE_SIGNING_ACCOUNT_NAME: 'example-account',
  AZURE_SIGNING_CERTIFICATE_PROFILE: 'example-profile',
  WINDOWS_SIGNER_SUBJECT: 'CN=Example Publisher, O=Example Publisher, L="Springfield, Region", S=State, C=US',
  WINDOWS_SIGNER_EKU: '1.3.6.1.4.1.311.97.242221699.625311035.127201735.767223184',
};

/** A child environment with none of the Windows signing secrets inherited from the test runner. */
function signingEnv(values) {
  const env = { ...process.env };
  for (const name of WINDOWS_SIGNING_SECRETS) delete env[name];
  return { ...env, ...values };
}

function runSigningCli(values, configPath) {
  return spawnSync(process.execPath, [SCRIPT, configPath], {
    encoding: 'utf8',
    env: signingEnv(values),
  });
}

test('no Windows signing secrets keeps the unsigned path and writes no signing config', (t) => {
  const dir = mkdtempSync(join(tmpdir(), 'easyhub-win-signing-'));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const configPath = join(dir, 'signing-config.json');

  assert.deepEqual(classifyWindowsSigning({}), { signed: false });
  const result = runSigningCli({}, configPath);
  assert.equal(result.status, 0, result.stdout + result.stderr);
  assert.deepEqual(JSON.parse(result.stdout), { signed: false, configPath: null });
  assert.equal(existsSync(configPath), false);
});

test('the full Windows credential set signs with the certificate publisher and profile', (t) => {
  const dir = mkdtempSync(join(tmpdir(), 'easyhub-win-signing-'));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const configPath = join(dir, 'signing-config.json');

  const plan = classifyWindowsSigning(SIGNED);
  assert.equal(plan.signed, true);
  assert.deepEqual(plan.config, {
    extends: 'file:electron-builder.yml',
    win: {
      azureSignOptions: {
        publisherName: SIGNED.WINDOWS_SIGNER_SUBJECT,
        endpoint: SIGNED.AZURE_SIGNING_ENDPOINT,
        codeSigningAccountName: SIGNED.AZURE_SIGNING_ACCOUNT_NAME,
        certificateProfileName: SIGNED.AZURE_SIGNING_CERTIFICATE_PROFILE,
      },
    },
  });

  const result = runSigningCli(SIGNED, configPath);
  assert.equal(result.status, 0, result.stdout + result.stderr);
  assert.deepEqual(JSON.parse(result.stdout), { signed: true, configPath });
  assert.deepEqual(JSON.parse(readFileSync(configPath, 'utf8')), plan.config);
});

test('a partial Windows signing set fails loudly and writes no config', (t) => {
  const dir = mkdtempSync(join(tmpdir(), 'easyhub-win-signing-'));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const configPath = join(dir, 'signing-config.json');

  for (const missing of WINDOWS_SIGNING_SECRETS) {
    const partial = { ...SIGNED, [missing]: '' };
    assert.throws(() => classifyWindowsSigning(partial), new RegExp(missing));
    const result = runSigningCli(partial, configPath);
    assert.equal(result.status, 1, missing);
    assert.match(result.stdout, /::error title=Windows signing configuration::/);
    assert.match(result.stdout, new RegExp(missing));
    assert.equal(existsSync(configPath), false, missing);
  }
  // A single secret, with none of the others, is partial too and must not fall back to unsigned.
  assert.throws(() => classifyWindowsSigning({ AZURE_TENANT_ID: 'tenant-id' }), /Missing:/);
});

test('the pin must be a certificate-profile EKU, not a placeholder or the public-trust marker', () => {
  const profile = SIGNED.WINDOWS_SIGNER_EKU;
  assert.equal(isCertificateProfileEku(profile), true);
  for (const invalid of [
    '1.3.6.1.5.5.7.3.3',
    '1.3.6.1.4.1.311.97.1.0',
    '1.3.6.1.4.1.311.97.',
    '1.3.6.1.4.1.311.97.12..3',
    '1.3.6.1.4.1.311.97.12a',
    'placeholder',
  ]) {
    assert.equal(isCertificateProfileEku(invalid), false, invalid);
    assert.throws(
      () => classifyWindowsSigning({ ...SIGNED, WINDOWS_SIGNER_EKU: invalid }),
      /not a certificate-profile EKU/
    );
  }
  assert.throws(() => classifyWindowsSigning({ ...SIGNED, WINDOWS_SIGNER_SUBJECT: '   ' }), /empty/);
});

test('desktop-package.yml wires the Windows signing gate, its secrets and the helper pin', () => {
  const workflow = load('desktop-package.yml');
  const declared = workflow.on.workflow_call.secrets;
  for (const name of WINDOWS_SIGNING_SECRETS) {
    assert.equal(declared[name]?.required, false, `${name} is an optional workflow secret`);
  }

  const steps = workflow.jobs.package.steps;
  const build = steps.find((step) => step.id === 'windows-package');
  assert.equal(build.if, "inputs.platform == 'win32'");
  for (const name of WINDOWS_SIGNING_SECRETS) {
    assert.equal(build.env[name], `\${{ secrets.${name} }}`, name);
  }
  assert.match(build.run, /node \.\.\/\.\.\/scripts\/ci\/windows-signing\.mjs/);
  assert.match(build.run, /if \(\$plan\.signed\)/);
  assert.match(build.run, /"signed=true" >> \$env:GITHUB_OUTPUT/);
  assert.match(build.run, /"signed=false" >> \$env:GITHUB_OUTPUT/);
  assert.match(build.run, /--win --x64 --publish never --config \$plan\.configPath/);
  assert.match(build.run, /::warning title=Unsigned Windows package::/);
  // The unsigned branch still runs the same plain packaging command as before.
  assert.match(build.run, /npx --no-install electron-builder --win --x64 --publish never\r?\n/);

  const verify = steps.find((step) => step.name === 'Verify Windows signatures');
  assert.equal(verify.if, "inputs.platform == 'win32' && steps.windows-package.outputs.signed == 'true'");
  assert.match(verify.run, /easyhub-secure-desktop\.exe' verify-image/);

  const prepare = workflow.jobs.prepare.steps;
  const pinEnv = {
    EASYHUB_SECURE_DESKTOP_SIGNER_SUBJECT: '${{ secrets.WINDOWS_SIGNER_SUBJECT }}',
    EASYHUB_SECURE_DESKTOP_SIGNER_EKU: '${{ secrets.WINDOWS_SIGNER_EKU }}',
  };
  const cacheKeys = prepare.find((step) => step.id === 'runtime-dependencies');
  for (const [name, value] of Object.entries(pinEnv)) assert.equal(cacheKeys.env[name], value, `cache key ${name}`);
  const runtime = prepare.find((step) => step.name === 'Prepare platform runtime');
  for (const [name, value] of Object.entries(pinEnv)) assert.equal(runtime.env[name], value, `runtime ${name}`);
});

test('release.yml and deploy.yml pass the Windows signing secrets to the Windows callers only', () => {
  const release = load('release.yml');
  const deploy = load('deploy.yml');
  for (const name of WINDOWS_SIGNING_SECRETS) {
    assert.equal(release.on.workflow_call.secrets[name]?.required, false, `release declares ${name}`);
    assert.equal(release.jobs['desktop-windows'].secrets[name], `\${{ secrets.${name} }}`, `release passes ${name}`);
    assert.equal(deploy.jobs.release.secrets[name], `\${{ secrets.${name} }}`, `deploy passes ${name}`);
  }
  // The prepare job receives only the public publisher pin, never the signing credentials.
  assert.deepEqual(Object.keys(release.jobs['desktop-windows-prepare'].secrets).sort(), [
    'WINDOWS_SIGNER_EKU',
    'WINDOWS_SIGNER_SUBJECT',
  ]);
  for (const [name, job] of Object.entries(release.jobs)) {
    if (
      job.uses?.endsWith('/desktop-package.yml') &&
      name !== 'desktop-windows' &&
      name !== 'desktop-windows-prepare'
    ) {
      assert.ok(
        !JSON.stringify(job.secrets ?? {}).includes('AZURE_') &&
          !JSON.stringify(job.secrets ?? {}).includes('WINDOWS_SIGNER_'),
        `${name} receives no Windows signing secrets`
      );
    }
  }
});
