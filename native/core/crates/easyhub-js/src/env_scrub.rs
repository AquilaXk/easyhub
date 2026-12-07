//! Subprocess environment-variable scrubbing shared across shell runs and skill scripts.
//! Patterns stay synchronized with `src/runtime/agent/orchestrator/tools/env-scrub.mjs`.
//! Secret-name patterns (`*PASS*`, `*DSN*`, `*CREDENTIAL*`, database connection/auth names)
//! follow DeerFlow's `env_policy.py` (MIT; see `NOTICE.md`).

// COUPLING: mirrored in `src/runtime/agent/orchestrator/tools/env-scrub.mjs`.
const LOADER_VARS: [&str; 20] = [
    "NODE_OPTIONS",
    "NODE_PATH",
    "LD_PRELOAD",
    "LD_LIBRARY_PATH",
    "DYLD_INSERT_LIBRARIES",
    "DYLD_LIBRARY_PATH",
    "PYTHONPATH",
    "RUBYLIB",
    "PERL5LIB",
    "BASH_ENV",
    "ENV",
    "SHELLOPTS",
    "GLOBIGNORE",
    "CDPATH",
    "PROMPT_COMMAND",
    "BASHOPTS",
    "IFS",
    "SSH_AUTH_SOCK",
    "GPG_AGENT_INFO",
    "GNUPGHOME",
];

// COUPLING: mirrored in `src/runtime/agent/orchestrator/tools/env-scrub.mjs`.
const SECRET_EXACT: [&str; 36] = [
    "AWS_ACCESS_KEY_ID",
    "AWS_SECRET_ACCESS_KEY",
    "AWS_SESSION_TOKEN",
    "AWS_WEB_IDENTITY_TOKEN_FILE",
    "AWS_CONTAINER_CREDENTIALS_RELATIVE_URI",
    "AWS_CONTAINER_CREDENTIALS_FULL_URI",
    "DATABASE_URL",
    "DATABASE_URI",
    "REDIS_URL",
    "MONGODB_URI",
    "MONGO_URL",
    "AMQP_URL",
    "RABBITMQ_URL",
    "POSTGRES_URL",
    "POSTGRESQL_URL",
    "MYSQL_URL",
    "CLICKHOUSE_URL",
    "CONNECTION_STRING",
    "CONN_STR",
    "MYSQL_PWD",
    "REDISCLI_AUTH",
    "REDIS_AUTH",
    "PGSERVICEFILE",
    "ANTHROPIC_API_KEY",
    "OPENAI_API_KEY",
    "GEMINI_API_KEY",
    "GOOGLE_API_KEY",
    "GOOGLE_APPLICATION_CREDENTIALS",
    "GH_PAT",
    "GITHUB_PAT",
    "STRIPE_SECRET_KEY",
    "SUPABASE_SERVICE_ROLE_KEY",
    "NPM_CONFIG__AUTH",
    "GIT_ASKPASS",
    "SSH_ASKPASS",
    "SUDO_ASKPASS",
];

// COUPLING: mirrored in `src/runtime/agent/orchestrator/tools/env-scrub.mjs`.
const SECRET_SUFFIXES: [&str; 11] = [
    "_SECRET_ACCESS_KEY",
    "_ACCESS_KEY",
    "_SESSION_TOKEN",
    "_AUTH_TOKEN",
    "_API_KEY",
    "_TOKEN",
    "_SECRET",
    "_PASSWORD",
    "_CREDENTIALS",
    "_PRIVATE_KEY",
    "_PAT",
];

// WHY: `*PASS*`, `*DSN*`, and `*CREDENTIAL*` catch abbreviated password vars (`DB_PASS`,
// `PGPASSFILE`, `*_ASKPASS`) and connection DSNs without matching benign `PWD`/`OLDPWD`/`GPG_KEY`.
// COUPLING: mirrored in `src/runtime/agent/orchestrator/tools/env-scrub.mjs`.
const SECRET_SUBSTRINGS: [&str; 3] = ["PASS", "DSN", "CREDENTIAL"];

// COUPLING: mirrored in `src/runtime/agent/orchestrator/tools/env-scrub.mjs`.
const PUBLIC_PREFIXES: [&str; 9] = ["NEXT_PUBLIC_", "NUXT_PUBLIC_", "VITE_", "REACT_APP_", "VUE_APP_", "EXPO_PUBLIC_", "GATSBY_", "STORYBOOK_", "PUBLIC_"];

// COUPLING: mirrored in `src/runtime/agent/orchestrator/tools/env-scrub.mjs`.
const RUNTIME_VARS: [&str; 8] = [
    "EASYHUB_ROOT",
    "NODE_ENV",
    "EASYHUB_DAEMON_HOST",
    "EASYHUB_WORKER_MODE",
    "EASYHUB_DAEMON_SPAWNED_FOR",
    "EASYHUB_SUPERVISOR_PID",
    "EASYHUB_SERVER_PID",
    "ELECTRON_RUN_AS_NODE",
];

fn is_loader_upper(upper: &str) -> bool {
    LOADER_VARS.contains(&upper) || upper.starts_with("DYLD_") || upper.starts_with("LD_")
}

fn is_public_upper(upper: &str) -> bool {
    PUBLIC_PREFIXES.iter().any(|prefix| upper.starts_with(prefix))
}

fn is_secret_upper(upper: &str) -> bool {
    if is_public_upper(upper) {
        return false;
    }
    SECRET_EXACT.contains(&upper)
        || SECRET_SUFFIXES.iter().any(|suffix| upper.ends_with(suffix))
        || SECRET_SUBSTRINGS.iter().any(|needle| upper.contains(needle))
}

fn is_runtime_upper(upper: &str) -> bool {
    RUNTIME_VARS.contains(&upper)
}

/// Whether `name` is a dynamic loader, shell-startup, or agent-socket injection variable.
pub fn is_loader_var(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    is_loader_upper(&upper)
}

/// Whether `name` looks like a provider, cloud, or database credential.
pub fn is_provider_secret(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    is_secret_upper(&upper)
}

/// Whether `name` is a host-runtime identity variable that children must not inherit.
pub fn is_runtime_root_var(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    is_runtime_upper(&upper)
}

/// Whether any scrubbing policy removes `name` (ASCII case-insensitive).
pub fn is_scrubbed(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    is_loader_upper(&upper) || is_secret_upper(&upper) || is_runtime_upper(&upper)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn case_insensitive_loader_secret_and_runtime_vars_are_scrubbed() {
        for name in [
            "NODE_OPTIONS",
            "node_options",
            "Ld_Preload",
            "dyld_framework_path",
            "SSH_AUTH_SOCK",
            "ssh_auth_sock",
            "OPENAI_API_KEY",
            "openai_api_key",
            "DATABASE_URL",
            "database_url",
            "REDIS_URL",
            "MONGODB_URI",
            "POSTGRES_URL",
            "MYSQL_PWD",
            "REDISCLI_AUTH",
            "PGSERVICEFILE",
            "DB_PASS",
            "db_pass",
            "PGPASSFILE",
            "GIT_ASKPASS",
            "ssh_askpass",
            "SUDO_ASKPASS",
            "SENTRY_DSN",
            "database_dsn",
            "CLOUD_CREDENTIAL_FILE",
            "npm_config__auth",
            "NPM_CONFIG__AUTH",
            "EASYHUB_ROOT",
            "easyhub_root",
            "electron_run_as_node",
            "Node_Env",
        ] {
            assert!(is_scrubbed(name), "{name} should be scrubbed");
        }
    }

    #[test]
    fn benign_and_public_vars_are_preserved() {
        for name in [
            "PATH",
            "HOME",
            "PWD",
            "OLDPWD",
            "AWS_REGION",
            "GITHUB_WORKSPACE",
            "NPM_CONFIG_CACHE",
            "GPG_KEY",
            "MY_KEY",
            "TOKEN_COUNT",
            "CUSTOM_LD_PATH",
            "NEXT_PUBLIC_API_KEY",
            "next_public_api_key",
            "VITE_FIREBASE_API_KEY",
            "PUBLIC_TOKEN",
            "NEXT_PUBLIC_SENTRY_DSN",
        ] {
            assert!(!is_scrubbed(name), "{name} should be preserved");
        }
    }
}
