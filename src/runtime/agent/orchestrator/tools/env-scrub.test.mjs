import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';

import { scrubLoaderVars, scrubProviderSecrets, scrubRuntimeRootVars } from './env-scrub.mjs';

test('loader scrub removes exact and wildcard injection keys in place, preserving ordinary configuration', () => {
  const env = {
    NODE_OPTIONS: '--require fixture',
    BASH_ENV: '/fixture/startup',
    SSH_AUTH_SOCK: '/fixture/agent',
    DYLD_FRAMEWORK_PATH: '/fixture/frameworks',
    LD_AUDIT: '/fixture/audit',
    PATH: '/fixture/bin',
    HOME: '/fixture/home',
    AWS_REGION: 'fixture-region',
    CUSTOM_LD_PATH: '/fixture/custom',
  };
  assert.equal(scrubLoaderVars(env), env);
  assert.deepEqual(env, {
    PATH: '/fixture/bin',
    HOME: '/fixture/home',
    AWS_REGION: 'fixture-region',
    CUSTOM_LD_PATH: '/fixture/custom',
  });
  assert.equal(scrubLoaderVars(env), env);
});

test('environment scrub boundaries preserve non-object inputs', () => {
  for (const value of [undefined, null, false, 0, 'fixture']) {
    assert.equal(scrubLoaderVars(value), value);
    assert.equal(scrubProviderSecrets(value), value);
    assert.equal(scrubRuntimeRootVars(value), value);
  }
});

test('secret scrub preserves public build keys and non-secret provider configuration', () => {
  const env = {
    AWS_ACCESS_KEY_ID: 'fixture-secret',
    DATABASE_URL: 'fixture-secret',
    CUSTOM_TOKEN: 'fixture-secret',
    npm_config__auth: 'fixture-secret',
    NEXT_PUBLIC_API_KEY: 'fixture-public',
    VITE_API_KEY: 'fixture-public',
    AWS_REGION: 'fixture-region',
    GPG_KEY: 'fixture-public',
    PATH: '/fixture/bin',
  };
  assert.equal(scrubProviderSecrets(env), env);
  assert.deepEqual(env, {
    NEXT_PUBLIC_API_KEY: 'fixture-public',
    VITE_API_KEY: 'fixture-public',
    AWS_REGION: 'fixture-region',
    GPG_KEY: 'fixture-public',
    PATH: '/fixture/bin',
  });
});

test('spawned children never inherit the Electron execution-mode switch', () => {
  // ELECTRON_RUN_AS_NODE=1 turns any Electron app the child launches into a
  // bare node interpreter, which swallows a leading `--` as its
  // end-of-options marker and rejects the app's own CLI flags.
  const env = {
    ELECTRON_RUN_AS_NODE: '1',
    PATH: '/usr/bin',
    EASYHUB_DATA_DIR: '/home/u/.easyhub/data',
  };
  scrubRuntimeRootVars(env);
  assert.equal(env.ELECTRON_RUN_AS_NODE, undefined);
  // The child still needs to locate its tools and user data.
  assert.equal(env.PATH, '/usr/bin');
  assert.equal(env.EASYHUB_DATA_DIR, '/home/u/.easyhub/data');
});

test('runtime-root scrub clears host identity and leaves user environment intact', () => {
  const env = {
    EASYHUB_ROOT: '/app/resources/runtime.asar',
    NODE_ENV: 'production',
    EASYHUB_DAEMON_HOST: '1',
    EASYHUB_WORKER_MODE: '1',
    EASYHUB_DAEMON_SPAWNED_FOR: 'session',
    EASYHUB_SUPERVISOR_PID: '4242',
    EASYHUB_SERVER_PID: '74976',
    ELECTRON_RUN_AS_NODE: '1',
    HOME: '/home/u',
  };
  assert.equal(scrubRuntimeRootVars(env), env);
  assert.deepEqual(env, { HOME: '/home/u' });
});

test('all scrubbers match case-insensitively and strip DB/DSN/PASS/ASKPASS credentials', () => {
  const loaderEnv = {
    node_options: '--require evil',
    Ld_Preload: '/tmp/evil.so',
    dyld_insert_libraries: '/tmp/evil.dylib',
    ssh_auth_sock: '/tmp/agent.sock',
    PATH: '/usr/bin',
  };
  scrubLoaderVars(loaderEnv);
  assert.deepEqual(loaderEnv, { PATH: '/usr/bin' });

  const secretEnv = {
    openai_api_key: 'sk-lower',
    Database_Url: 'postgres://u:p@h/db',
    REDIS_URL: 'redis://:pw@h',
    MONGODB_URI: 'mongodb://u:p@h',
    MYSQL_PWD: 'pw',
    REDISCLI_AUTH: 'pw',
    PGSERVICEFILE: '/home/u/.pg_service.conf',
    DB_PASS: 'pw',
    db_pass: 'pw',
    PGPASSFILE: '/home/u/.pgpass',
    GIT_ASKPASS: '/usr/bin/askpass',
    ssh_askpass: '/usr/bin/askpass',
    SUDO_ASKPASS: '/usr/bin/askpass',
    SENTRY_DSN: 'https://key@sentry.example/1',
    database_dsn: 'postgres://dsn',
    CLOUD_CREDENTIAL_FILE: '/tmp/creds.json',
    next_public_api_key: 'pub',
    PWD: '/work',
    OLDPWD: '/prev',
    GPG_KEY: 'ABC123',
  };
  scrubProviderSecrets(secretEnv);
  assert.deepEqual(secretEnv, {
    next_public_api_key: 'pub',
    PWD: '/work',
    OLDPWD: '/prev',
    GPG_KEY: 'ABC123',
  });

  const runtimeEnv = {
    easyhub_root: '/app',
    electron_run_as_node: '1',
    Node_Env: 'production',
    HOME: '/home/u',
  };
  scrubRuntimeRootVars(runtimeEnv);
  assert.deepEqual(runtimeEnv, { HOME: '/home/u' });
});

test('JS env-scrub lists stay pinned to Rust easyhub-js/src/env_scrub.rs', () => {
  const jsSource = readFileSync(new URL('./env-scrub.mjs', import.meta.url), 'utf8');
  const rustSource = readFileSync(
    new URL('../../../../../native/core/crates/easyhub-js/src/env_scrub.rs', import.meta.url),
    'utf8'
  );
  const extractRustList = (name) => {
    const match = new RegExp(`const ${name}:\\s*\\[&str;\\s*\\d+\\]\\s*=\\s*\\[([^\\]]+)\\]`, 's').exec(rustSource);
    assert.ok(match, `Rust constant ${name} must exist`);
    return [...match[1].matchAll(/"([^"]+)"/g)].map((m) => m[1]).sort();
  };
  const extractJsSet = (name) => {
    const match = new RegExp(`const ${name}\\s*=\\s*new Set\\(\\[([^\\]]+)\\]\\)`, 's').exec(jsSource);
    assert.ok(match, `JS Set ${name} must exist`);
    return [...match[1].matchAll(/'([^']+)'/g)].map((m) => m[1]).sort();
  };

  assert.deepEqual(extractJsSet('LOADER_VARS'), extractRustList('LOADER_VARS'));
  assert.deepEqual(extractJsSet('SECRET_EXACT'), extractRustList('SECRET_EXACT'));
  assert.deepEqual(extractJsSet('RUNTIME_VARS'), extractRustList('RUNTIME_VARS'));
});
