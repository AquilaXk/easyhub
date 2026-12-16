// Selects the Windows installer signing path from the release's signing secrets.
//
// All-or-nothing: none of the secrets leaves the package unsigned with a notice,
// a partial set fails the build instead of shipping an unsigned or mis-pinned
// installer, and the full set writes the electron-builder config overlay that
// signs through the Artifact Signing certificate profile. The publisher subject
// and certificate-profile EKU are also compiled into the secure-desktop helper
// as its release signer pin (EASYHUB_SECURE_DESKTOP_SIGNER_SUBJECT / _EKU).
import { writeFile } from 'node:fs/promises';
import { resolve } from 'node:path';
import { pathToFileURL } from 'node:url';

export const WINDOWS_SIGNING_SECRETS = Object.freeze([
  'AZURE_TENANT_ID',
  'AZURE_CLIENT_ID',
  'AZURE_CLIENT_SECRET',
  'AZURE_SIGNING_ENDPOINT',
  'AZURE_SIGNING_ACCOUNT_NAME',
  'AZURE_SIGNING_CERTIFICATE_PROFILE',
  'WINDOWS_SIGNER_SUBJECT',
  'WINDOWS_SIGNER_EKU',
]);

const PROFILE_EKU_PREFIX = '1.3.6.1.4.1.311.97.';
const PUBLIC_TRUST_MARKER_EKU = '1.3.6.1.4.1.311.97.1.0';

/** Whether `eku` names one certificate profile rather than the generic public-trust marker. */
export function isCertificateProfileEku(eku) {
  return (
    eku !== PUBLIC_TRUST_MARKER_EKU &&
    eku.startsWith(PROFILE_EKU_PREFIX) &&
    eku
      .slice(PROFILE_EKU_PREFIX.length)
      .split('.')
      .every((arc) => /^[0-9]+$/.test(arc))
  );
}

/** The electron-builder config overlay for a signed build; `extends` resolves from the desktop package directory. */
export function windowsSigningConfig(env) {
  return {
    extends: 'file:electron-builder.yml',
    win: {
      azureSignOptions: {
        publisherName: env.WINDOWS_SIGNER_SUBJECT,
        endpoint: env.AZURE_SIGNING_ENDPOINT,
        codeSigningAccountName: env.AZURE_SIGNING_ACCOUNT_NAME,
        certificateProfileName: env.AZURE_SIGNING_CERTIFICATE_PROFILE,
      },
    },
  };
}

/** Reads the eight signing secrets: none = unsigned, all = signed config, any partial set = error. */
export function classifyWindowsSigning(env) {
  const present = WINDOWS_SIGNING_SECRETS.filter((name) => typeof env[name] === 'string' && env[name].length > 0);
  if (present.length === 0) return { signed: false };
  if (present.length !== WINDOWS_SIGNING_SECRETS.length) {
    const missing = WINDOWS_SIGNING_SECRETS.filter((name) => !present.includes(name));
    throw new Error(
      `Windows signing is partially configured; configure all ${WINDOWS_SIGNING_SECRETS.length} secrets or none. Missing: ${missing.join(', ')}.`
    );
  }
  if (env.WINDOWS_SIGNER_SUBJECT.trim() === '') {
    throw new Error('WINDOWS_SIGNER_SUBJECT is empty.');
  }
  if (!isCertificateProfileEku(env.WINDOWS_SIGNER_EKU)) {
    throw new Error(`WINDOWS_SIGNER_EKU ${JSON.stringify(env.WINDOWS_SIGNER_EKU)} is not a certificate-profile EKU.`);
  }
  return { signed: true, config: windowsSigningConfig(env) };
}

async function main(args) {
  const configPath = args[0];
  try {
    const plan = classifyWindowsSigning(process.env);
    if (!plan.signed) {
      process.stdout.write(`${JSON.stringify({ signed: false, configPath: null })}\n`);
      return;
    }
    if (!configPath) throw new Error('an output path for the signing config is required when signing is enabled.');
    const resolved = resolve(configPath);
    await writeFile(resolved, `${JSON.stringify(plan.config, null, 2)}\n`, { mode: 0o600 });
    process.stdout.write(`${JSON.stringify({ signed: true, configPath: resolved })}\n`);
  } catch (error) {
    process.stdout.write(`::error title=Windows signing configuration::${error.message}\n`);
    process.exitCode = 1;
  }
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  await main(process.argv.slice(2));
}
