// COUPLING: mirrored in `native/core/crates/easyhub-js/src/env_scrub.rs`.
// Secret-name patterns (`*PASS*`, `*DSN*`, `*CREDENTIAL*`, DB/auth exact names) follow DeerFlow's `env_policy.py` (MIT; see `NOTICE.md`).
const LOADER_VARS = new Set([
  'NODE_OPTIONS',
  'NODE_PATH',
  'LD_PRELOAD',
  'LD_LIBRARY_PATH',
  'DYLD_INSERT_LIBRARIES',
  'DYLD_LIBRARY_PATH',
  'PYTHONPATH',
  'RUBYLIB',
  'PERL5LIB',
  'BASH_ENV',
  'ENV',
  'SHELLOPTS',
  'GLOBIGNORE',
  'CDPATH',
  'PROMPT_COMMAND',
  'BASHOPTS',
  'IFS',
  'SSH_AUTH_SOCK',
  'GPG_AGENT_INFO',
  'GNUPGHOME',
]);

const SECRET_SUFFIX_RE =
  /(_SECRET_ACCESS_KEY|_ACCESS_KEY|_SESSION_TOKEN|_AUTH_TOKEN|_API_KEY|_TOKEN|_SECRET|_PASSWORD|_CREDENTIALS|_PRIVATE_KEY|_PAT)$/;
// WHY: `*PASS*`, `*DSN*`, and `*CREDENTIAL*` catch abbreviated passwords (`DB_PASS`,
// `PGPASSFILE`, `*_ASKPASS`) and connection DSNs while preserving `PWD`/`OLDPWD`/`GPG_KEY`.
const SECRET_SUBSTRING_RE = /(PASS|DSN|CREDENTIAL)/;
const PUBLIC_PREFIX_RE =
  /^(?:NEXT_PUBLIC_|NUXT_PUBLIC_|VITE_|REACT_APP_|VUE_APP_|EXPO_PUBLIC_|GATSBY_|STORYBOOK_|PUBLIC_)/;
const SECRET_EXACT = new Set([
  'AWS_ACCESS_KEY_ID',
  'AWS_SECRET_ACCESS_KEY',
  'AWS_SESSION_TOKEN',
  'AWS_WEB_IDENTITY_TOKEN_FILE',
  'AWS_CONTAINER_CREDENTIALS_RELATIVE_URI',
  'AWS_CONTAINER_CREDENTIALS_FULL_URI',
  'DATABASE_URL',
  'DATABASE_URI',
  'REDIS_URL',
  'MONGODB_URI',
  'MONGO_URL',
  'AMQP_URL',
  'RABBITMQ_URL',
  'POSTGRES_URL',
  'POSTGRESQL_URL',
  'MYSQL_URL',
  'CLICKHOUSE_URL',
  'CONNECTION_STRING',
  'CONN_STR',
  'MYSQL_PWD',
  'REDISCLI_AUTH',
  'REDIS_AUTH',
  'PGSERVICEFILE',
  'ANTHROPIC_API_KEY',
  'OPENAI_API_KEY',
  'GEMINI_API_KEY',
  'GOOGLE_API_KEY',
  'GOOGLE_APPLICATION_CREDENTIALS',
  'GH_PAT',
  'GITHUB_PAT',
  'STRIPE_SECRET_KEY',
  'SUPABASE_SERVICE_ROLE_KEY',
  'NPM_CONFIG__AUTH',
  'GIT_ASKPASS',
  'SSH_ASKPASS',
  'SUDO_ASKPASS',
]);

const RUNTIME_VARS = new Set([
  'EASYHUB_ROOT',
  'NODE_ENV',
  'EASYHUB_DAEMON_HOST',
  'EASYHUB_WORKER_MODE',
  'EASYHUB_DAEMON_SPAWNED_FOR',
  'EASYHUB_SUPERVISOR_PID',
  'EASYHUB_SERVER_PID',
  'ELECTRON_RUN_AS_NODE',
]);

export function scrubLoaderVars(env) {
  if (!env || typeof env !== 'object') return env;
  for (const k of Object.keys(env)) {
    const upper = k.toUpperCase();
    if (LOADER_VARS.has(upper) || upper.startsWith('DYLD_') || upper.startsWith('LD_')) {
      delete env[k];
    }
  }
  return env;
}

export function scrubProviderSecrets(env) {
  if (!env || typeof env !== 'object') return env;
  for (const k of Object.keys(env)) {
    const upper = k.toUpperCase();
    if (
      !PUBLIC_PREFIX_RE.test(upper) &&
      (SECRET_EXACT.has(upper) || SECRET_SUFFIX_RE.test(upper) || SECRET_SUBSTRING_RE.test(upper))
    ) {
      delete env[k];
    }
  }
  return env;
}

export function scrubRuntimeRootVars(env) {
  if (!env || typeof env !== 'object') return env;
  for (const k of Object.keys(env)) {
    if (RUNTIME_VARS.has(k.toUpperCase())) {
      delete env[k];
    }
  }
  return env;
}
