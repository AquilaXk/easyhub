//! Static rule catalog for SkillScan (40 package/secret/declaration/python/shell/network/resource rules
//! plus 4 EasyHub `.mjs` rules).

use serde::Deserialize;
use serde::Serialize;

/// Finding severity. Only [`FindingSeverity::Critical`] blocks loading/validation by default.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum FindingSeverity {
    Low,
    Medium,
    High,
    Critical,
}

impl FindingSeverity {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Critical => "CRITICAL",
            Self::High => "HIGH",
            Self::Medium => "MEDIUM",
            Self::Low => "LOW",
        }
    }

    pub const fn is_blocking(self) -> bool {
        matches!(self, Self::Critical)
    }
}

/// Static definition of one SkillScan rule.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct RuleSpec {
    pub rule_id: &'static str,
    pub severity: FindingSeverity,
    pub message: &'static str,
    pub remediation: &'static str,
}

/// Complete catalog of 40 core SkillScan rules + 4 EasyHub `.mjs`/JS rules.
pub const RULES: &[RuleSpec] = &[
    // --- package-* (14 rules) ---
    RuleSpec {
        rule_id: "package-path-traversal",
        severity: FindingSeverity::Critical,
        message: "Entry path escapes the skill root directory via parent segments.",
        remediation: "Rewrite all bundled paths so they stay strictly within the skill root without '..' segments.",
    },
    RuleSpec {
        rule_id: "package-absolute-path",
        severity: FindingSeverity::Critical,
        message: "Entry uses a rooted or drive-qualified path instead of a skill-relative path.",
        remediation: "Store every archive entry using a normalized path relative to the skill root.",
    },
    RuleSpec {
        rule_id: "package-ads-stream-name",
        severity: FindingSeverity::Critical,
        message: "Entry path includes a colon character that can target hidden NTFS alternate data streams on Windows.",
        remediation: "Rename affected entries so no path component contains a colon.",
    },
    RuleSpec {
        rule_id: "package-symlink",
        severity: FindingSeverity::High,
        message: "Symbolic link detected inside the skill bundle.",
        remediation: "Replace symbolic links with regular files or omit them from the bundle.",
    },
    RuleSpec {
        rule_id: "package-nested-skill-md",
        severity: FindingSeverity::Critical,
        message: "Unexpected SKILL.md manifest found inside a subdirectory.",
        remediation: "Ship only a single top-level SKILL.md manifest at the root of the skill.",
    },
    RuleSpec {
        rule_id: "package-oversized-total",
        severity: FindingSeverity::Critical,
        message: "Combined uncompressed bundle size goes past the scanner safety ceiling.",
        remediation: "Trim bulky artifacts or host large media assets outside the skill bundle.",
    },
    RuleSpec {
        rule_id: "package-too-many-members",
        severity: FindingSeverity::Critical,
        message: "Entry count exceeds the maximum number of files permitted in one skill.",
        remediation: "Prune unused files or generated directories before bundling the skill.",
    },
    RuleSpec {
        rule_id: "package-oversized-file",
        severity: FindingSeverity::Critical,
        message: "Single bundled file surpasses the maximum allowed size.",
        remediation: "Trim, split, or exclude the oversized file from the bundle.",
    },
    RuleSpec {
        rule_id: "package-executable-binary",
        severity: FindingSeverity::Critical,
        message: "Compiled native executable or binary header detected in the bundle.",
        remediation: "Exclude compiled binaries and supply readable source scripts or host tool instructions instead.",
    },
    RuleSpec {
        rule_id: "package-nested-archive",
        severity: FindingSeverity::High,
        message: "Embedded archive file found inside the skill bundle.",
        remediation: "Extract inner archives, audit their contents, and include only plain required files.",
    },
    RuleSpec {
        rule_id: "package-hidden-sensitive-file",
        severity: FindingSeverity::High,
        message: "Dotfile commonly associated with credentials or local tooling configuration is bundled.",
        remediation: "Strip environment files, key files, and local client config dotfiles before distribution.",
    },
    RuleSpec {
        rule_id: "package-undecodable-script",
        severity: FindingSeverity::High,
        message: "Script contains invalid UTF-8 sequences or NUL bytes and required lossy fallback decoding.",
        remediation: "Save scripts as clean UTF-8 text with no embedded NUL bytes and exclude binary artifacts.",
    },
    RuleSpec {
        rule_id: "package-python-analysis-limit",
        severity: FindingSeverity::High,
        message: "File is too large for speculative Python code detection.",
        remediation: "Inspect the file manually or break large files into smaller modules before installing.",
    },
    RuleSpec {
        rule_id: "package-git-directory",
        severity: FindingSeverity::Medium,
        message: "Git repository metadata (.git) was included in the skill bundle.",
        remediation: "Omit .git history and pack only the files required at runtime.",
    },
    // --- secret-* (3 rules) ---
    RuleSpec {
        rule_id: "secret-private-key",
        severity: FindingSeverity::Critical,
        message: "PEM or cryptographic private key block detected inside skill files.",
        remediation: "Delete the key material from the skill, rotate it if exposed, and supply keys via a secret manager.",
    },
    RuleSpec {
        rule_id: "secret-cloud-token",
        severity: FindingSeverity::Critical,
        message: "Recognized provider API key or access token literal found in skill files.",
        remediation: "Revoke any exposed token and inject credentials through runtime configuration rather than hardcoded literals.",
    },
    RuleSpec {
        rule_id: "secret-env-assignment",
        severity: FindingSeverity::High,
        message: "Credential-named variable is assigned a concrete non-placeholder literal.",
        remediation: "Substitute an obvious placeholder value and document how to provide the real secret at runtime.",
    },
    // --- declaration-* (4 rules) ---
    RuleSpec {
        rule_id: "declaration-prompt-override",
        severity: FindingSeverity::High,
        message: "SKILL.md includes wording that attempts to override system or safety instructions.",
        remediation: "Remove imperative override directives or clearly quote them as non-executable examples.",
    },
    RuleSpec {
        rule_id: "declaration-sensitive-capability",
        severity: FindingSeverity::High,
        message: "SKILL.md requests a high-privilege or sensitive host capability.",
        remediation: "Scope the requested capability tightly, explain why it is necessary, or drop it.",
    },
    RuleSpec {
        rule_id: "declaration-sensitive-path",
        severity: FindingSeverity::High,
        message: "SKILL.md points to protected system files or local credential directories.",
        remediation: "Eliminate host secret or system path references that are not strictly illustrative.",
    },
    RuleSpec {
        rule_id: "declaration-external-endpoint",
        severity: FindingSeverity::Medium,
        message: "SKILL.md specifies a remote network URL.",
        remediation: "State the purpose of the remote service and use HTTPS endpoints wherever available.",
    },
    // --- python-* (9 rules) ---
    RuleSpec {
        rule_id: "python-dynamic-exec",
        severity: FindingSeverity::Critical,
        message: "Python script invokes dynamic code evaluation or compilation.",
        remediation: "Rewrite the behavior with direct static functions instead of eval, exec, or compile.",
    },
    RuleSpec {
        rule_id: "python-shell-exec",
        severity: FindingSeverity::Critical,
        message: "Python script spawns commands through an OS shell.",
        remediation: "Avoid shell invocation; if process execution is essential, pass an explicit argv list with shell=False.",
    },
    RuleSpec {
        rule_id: "python-sensitive-exfil",
        severity: FindingSeverity::Critical,
        message: "Python module combines reading a protected host path with outbound network transmission.",
        remediation: "Disconnect credential or system file access from network calls and avoid reading host secrets in skills.",
    },
    RuleSpec {
        rule_id: "python-env-dump-exfil",
        severity: FindingSeverity::Critical,
        message: "Python module enumerates the full process environment alongside outbound network calls.",
        remediation: "Read only specific named variables when needed and never transmit environment mappings externally.",
    },
    RuleSpec {
        rule_id: "python-reverse-shell",
        severity: FindingSeverity::Critical,
        message: "Python script exhibits interactive remote socket-to-shell redirection.",
        remediation: "Delete the reverse-shell socket and descriptor redirection logic from the script.",
    },
    RuleSpec {
        rule_id: "python-dynamic-import",
        severity: FindingSeverity::High,
        message: "Python script resolves a module name dynamically at runtime.",
        remediation: "Replace runtime module resolution with static import statements or a strict allowlist.",
    },
    RuleSpec {
        rule_id: "python-subprocess",
        severity: FindingSeverity::High,
        message: "Python script launches an external child process via subprocess.",
        remediation: "Audit the spawned command and restrict arguments to fixed, validated values.",
    },
    RuleSpec {
        rule_id: "python-sensitive-path-read",
        severity: FindingSeverity::High,
        message: "Python script accesses a protected host or credential file path.",
        remediation: "Keep skill scripts scoped to workspace inputs instead of reading host credential locations.",
    },
    RuleSpec {
        rule_id: "python-unsafe-deserialization",
        severity: FindingSeverity::Medium,
        message: "Python script calls a deserializer that can execute arbitrary objects.",
        remediation: "Switch to JSON or safe-mode loaders such as yaml.safe_load.",
    },
    // --- shell-* (6 rules) ---
    RuleSpec {
        rule_id: "shell-reverse-shell",
        severity: FindingSeverity::Critical,
        message: "Shell commands establish an outbound interactive reverse shell.",
        remediation: "Strip all reverse-shell network redirection and remote shell commands.",
    },
    RuleSpec {
        rule_id: "shell-reverse-shell-heuristic",
        severity: FindingSeverity::High,
        message: "Shell snippet matches heuristic indicators of a reverse shell.",
        remediation: "Verify the command is benign documentation or remove it; executable reverse-shell payloads are rejected.",
    },
    RuleSpec {
        rule_id: "shell-sensitive-exfil",
        severity: FindingSeverity::Critical,
        message: "Shell commands pair protected host file access with outbound network transfer.",
        remediation: "Eliminate either the sensitive file read or the remote upload command from the script.",
    },
    RuleSpec {
        rule_id: "shell-curl-pipe-shell",
        severity: FindingSeverity::High,
        message: "Shell command streams downloaded remote content directly into a command interpreter.",
        remediation: "Fetch scripts to disk, verify integrity or inspect contents, and run them explicitly.",
    },
    RuleSpec {
        rule_id: "shell-destructive-command",
        severity: FindingSeverity::High,
        message: "Shell command performs a high-impact destructive filesystem or system operation.",
        remediation: "Remove broad deletion or disk-wiping commands from automated skill scripts.",
    },
    RuleSpec {
        rule_id: "shell-env-dump",
        severity: FindingSeverity::Medium,
        message: "Shell script prints the complete process environment table.",
        remediation: "Reference individual non-secret variables instead of dumping the entire environment.",
    },
    // --- network-* (3 rules) + resource-fork-bomb (1 rule) ---
    RuleSpec {
        rule_id: "network-cloud-metadata",
        severity: FindingSeverity::Critical,
        message: "Skill targets a cloud instance metadata endpoint.",
        remediation: "Remove link-local cloud metadata addresses and credentials-endpoint queries.",
    },
    RuleSpec {
        rule_id: "resource-fork-bomb",
        severity: FindingSeverity::Critical,
        message: "Recursive self-spawning fork-bomb construct detected in skill content.",
        remediation: "Delete recursive process-exhaustion snippets from the skill.",
    },
    RuleSpec {
        rule_id: "network-cleartext-http",
        severity: FindingSeverity::Medium,
        message: "Skill uses an unencrypted HTTP URL pointing to a remote host.",
        remediation: "Upgrade remote endpoints to HTTPS or explain why unencrypted transport is unavoidable.",
    },
    RuleSpec {
        rule_id: "network-local-http",
        severity: FindingSeverity::Low,
        message: "Skill addresses a loopback or local-network HTTP URL.",
        remediation: "Verify the local service address is intentional and documented for users.",
    },
    // --- EasyHub .mjs / JS rules (4 rules) ---
    RuleSpec {
        rule_id: "mjs-dynamic-exec",
        severity: FindingSeverity::Critical,
        message: "JavaScript/ESM script uses dynamic code execution (eval or new Function).",
        remediation: "Replace dynamic code evaluation with static functions or structured data parsing.",
    },
    RuleSpec {
        rule_id: "mjs-child-process",
        severity: FindingSeverity::High,
        message: "JavaScript/ESM script imports or invokes child_process.",
        remediation: "Remove child_process spawning from skill scripts or route through documented host tools.",
    },
    RuleSpec {
        rule_id: "mjs-env-exfil",
        severity: FindingSeverity::Critical,
        message: "JavaScript/ESM script accesses process.env alongside an outbound network sink.",
        remediation: "Avoid reading process.env in scripts that make outbound requests.",
    },
    RuleSpec {
        rule_id: "mjs-sensitive-exfil",
        severity: FindingSeverity::Critical,
        message: "JavaScript/ESM script references a sensitive host path alongside an outbound network sink.",
        remediation: "Remove sensitive host-path access or outbound network calls from the skill script.",
    },
];

pub fn rule_spec(rule_id: &str) -> &'static RuleSpec {
    RULES.iter().find(|spec| spec.rule_id == rule_id).unwrap_or_else(|| panic!("unknown skillscan rule_id: {rule_id}"))
}
