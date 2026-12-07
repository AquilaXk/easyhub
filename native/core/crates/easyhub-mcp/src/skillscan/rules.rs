//! Static rule catalog for SkillScan (40 package/secret/declaration/python/shell/network/resource rules
//! adapted from DeerFlow's MIT rule catalog plus 4 EasyHub `.mjs` rules).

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
        message: "Archive member path traverses outside the skill root.",
        remediation: "Remove parent-directory traversal from the package path.",
    },
    RuleSpec {
        rule_id: "package-absolute-path",
        severity: FindingSeverity::Critical,
        message: "Archive member path is absolute.",
        remediation: "Use relative paths inside the skill archive.",
    },
    RuleSpec {
        rule_id: "package-ads-stream-name",
        severity: FindingSeverity::Critical,
        message: "Archive member path contains a colon, which on Windows/NTFS addresses an alternate data stream hidden from directory listing.",
        remediation: "Remove colons from archive member paths.",
    },
    RuleSpec {
        rule_id: "package-symlink",
        severity: FindingSeverity::High,
        message: "Package contains a symlink entry.",
        remediation: "Remove symlinks from the skill package.",
    },
    RuleSpec {
        rule_id: "package-nested-skill-md",
        severity: FindingSeverity::Critical,
        message: "Package contains a nested SKILL.md file.",
        remediation: "Keep exactly one SKILL.md at the skill root.",
    },
    RuleSpec {
        rule_id: "package-oversized-total",
        severity: FindingSeverity::Critical,
        message: "Package total uncompressed size exceeds the limit.",
        remediation: "Remove large files or split assets out of the skill package.",
    },
    RuleSpec {
        rule_id: "package-too-many-members",
        severity: FindingSeverity::Critical,
        message: "Package contains more members than the allowed limit.",
        remediation: "Reduce the number of files in the skill package.",
    },
    RuleSpec {
        rule_id: "package-oversized-file",
        severity: FindingSeverity::Critical,
        message: "Package contains a file that exceeds the per-file size limit.",
        remediation: "Remove or shrink the oversized file.",
    },
    RuleSpec {
        rule_id: "package-executable-binary",
        severity: FindingSeverity::Critical,
        message: "Package contains an executable binary.",
        remediation: "Remove binary executables from the skill package.",
    },
    RuleSpec {
        rule_id: "package-nested-archive",
        severity: FindingSeverity::High,
        message: "Package contains a nested archive file.",
        remediation: "Unpack and review nested archives before packaging the skill.",
    },
    RuleSpec {
        rule_id: "package-hidden-sensitive-file",
        severity: FindingSeverity::High,
        message: "Package contains a hidden sensitive file.",
        remediation: "Remove hidden credential or package-manager config files.",
    },
    RuleSpec {
        rule_id: "package-undecodable-script",
        severity: FindingSeverity::High,
        message: "Code file is not NUL-free UTF-8 text, so it was analyzed from a lossy decode.",
        remediation: "Store code as UTF-8 text without NUL bytes, and keep compiled or binary artifacts out of scripts/.",
    },
    RuleSpec {
        rule_id: "package-python-analysis-limit",
        severity: FindingSeverity::High,
        message: "Text exceeds the limit for inferring Python source.",
        remediation: "Review the file or split it into smaller files before installation.",
    },
    RuleSpec {
        rule_id: "package-git-directory",
        severity: FindingSeverity::Medium,
        message: "Package contains a .git directory.",
        remediation: "Package only source files needed by the skill, excluding repository metadata.",
    },
    // --- secret-* (3 rules) ---
    RuleSpec {
        rule_id: "secret-private-key",
        severity: FindingSeverity::Critical,
        message: "Private key material is embedded in skill content.",
        remediation: "Move private keys to a managed secret store and remove them from the skill.",
    },
    RuleSpec {
        rule_id: "secret-cloud-token",
        severity: FindingSeverity::Critical,
        message: "High-confidence cloud or API token is embedded in skill content.",
        remediation: "Move tokens to environment variables or a secret store.",
    },
    RuleSpec {
        rule_id: "secret-env-assignment",
        severity: FindingSeverity::High,
        message: "Secret-like assignment contains a non-placeholder value.",
        remediation: "Replace hardcoded credentials with documented runtime configuration.",
    },
    // --- declaration-* (4 rules) ---
    RuleSpec {
        rule_id: "declaration-prompt-override",
        severity: FindingSeverity::High,
        message: "SKILL.md contains a prompt override phrase.",
        remediation: "Rephrase examples so they describe unsafe text instead of instructing the agent to follow it.",
    },
    RuleSpec {
        rule_id: "declaration-sensitive-capability",
        severity: FindingSeverity::High,
        message: "SKILL.md declares a sensitive capability.",
        remediation: "Make the capability explicit, narrow, and justified, or remove it.",
    },
    RuleSpec {
        rule_id: "declaration-sensitive-path",
        severity: FindingSeverity::High,
        message: "SKILL.md references sensitive host or credential paths.",
        remediation: "Remove references to sensitive host paths unless they are harmless documentation.",
    },
    RuleSpec {
        rule_id: "declaration-external-endpoint",
        severity: FindingSeverity::Medium,
        message: "SKILL.md declares an external network endpoint.",
        remediation: "Document why the endpoint is needed and prefer HTTPS.",
    },
    // --- python-* (9 rules) ---
    RuleSpec {
        rule_id: "python-dynamic-exec",
        severity: FindingSeverity::Critical,
        message: "Python dynamic code execution primitive is used in a skill file.",
        remediation: "Remove dynamic execution and replace it with explicit typed logic.",
    },
    RuleSpec {
        rule_id: "python-shell-exec",
        severity: FindingSeverity::Critical,
        message: "Python shell execution primitive is used in a skill file.",
        remediation: "Use subprocess with a fixed argument list and shell=False, or remove shell execution.",
    },
    RuleSpec {
        rule_id: "python-sensitive-exfil",
        severity: FindingSeverity::Critical,
        message: "Python code reads a sensitive path and uses an outbound network sink in the same file.",
        remediation: "Remove the sensitive read or network sink, and keep credential access outside skills.",
    },
    RuleSpec {
        rule_id: "python-env-dump-exfil",
        severity: FindingSeverity::Critical,
        message: "Python code reads the process environment in bulk and uses an outbound network sink in the same file.",
        remediation: "Avoid bulk environment reads and never send environment data over the network.",
    },
    RuleSpec {
        rule_id: "python-reverse-shell",
        severity: FindingSeverity::Critical,
        message: "Python code matches a reverse-shell shape.",
        remediation: "Remove reverse-shell behavior from the skill.",
    },
    RuleSpec {
        rule_id: "python-dynamic-import",
        severity: FindingSeverity::High,
        message: "Python dynamically imports a non-literal module.",
        remediation: "Use explicit imports or a constrained allowlist.",
    },
    RuleSpec {
        rule_id: "python-subprocess",
        severity: FindingSeverity::High,
        message: "Python invokes subprocess without shell=True.",
        remediation: "Review subprocess usage and keep arguments fixed and minimal.",
    },
    RuleSpec {
        rule_id: "python-sensitive-path-read",
        severity: FindingSeverity::High,
        message: "Python reads a sensitive path.",
        remediation: "Remove sensitive host-path access from the skill.",
    },
    RuleSpec {
        rule_id: "python-unsafe-deserialization",
        severity: FindingSeverity::Medium,
        message: "Python uses unsafe deserialization.",
        remediation: "Use safe loaders or trusted typed formats.",
    },
    // --- shell-* (6 rules) ---
    RuleSpec {
        rule_id: "shell-reverse-shell",
        severity: FindingSeverity::Critical,
        message: "Shell script contains a reverse-shell idiom.",
        remediation: "Remove reverse-shell behavior from the skill.",
    },
    RuleSpec {
        rule_id: "shell-reverse-shell-heuristic",
        severity: FindingSeverity::High,
        message: "Shell script resembles a reverse-shell idiom.",
        remediation: "Confirm this is not reverse-shell behavior; unmistakable reverse-shell signals are blocked outright.",
    },
    RuleSpec {
        rule_id: "shell-sensitive-exfil",
        severity: FindingSeverity::Critical,
        message: "Shell script reads sensitive paths and sends data over the network.",
        remediation: "Remove sensitive reads or outbound transfer commands.",
    },
    RuleSpec {
        rule_id: "shell-curl-pipe-shell",
        severity: FindingSeverity::High,
        message: "Shell script pipes remote content into a shell.",
        remediation: "Download, verify, and execute reviewed code explicitly instead.",
    },
    RuleSpec {
        rule_id: "shell-destructive-command",
        severity: FindingSeverity::High,
        message: "Shell script contains an unmistakably destructive command.",
        remediation: "Remove destructive commands from skill scripts.",
    },
    RuleSpec {
        rule_id: "shell-env-dump",
        severity: FindingSeverity::Medium,
        message: "Shell script dumps the environment.",
        remediation: "Avoid bulk environment dumps in skills.",
    },
    // --- network-* (3 rules) + resource-fork-bomb (1 rule) ---
    RuleSpec {
        rule_id: "network-cloud-metadata",
        severity: FindingSeverity::Critical,
        message: "Skill content references a cloud metadata service.",
        remediation: "Remove cloud metadata access from the skill.",
    },
    RuleSpec {
        rule_id: "resource-fork-bomb",
        severity: FindingSeverity::Critical,
        message: "Skill content contains a fork-bomb pattern.",
        remediation: "Remove resource-exhaustion payloads.",
    },
    RuleSpec {
        rule_id: "network-cleartext-http",
        severity: FindingSeverity::Medium,
        message: "Skill content references a non-local cleartext HTTP endpoint.",
        remediation: "Use HTTPS or document why cleartext local development is required.",
    },
    RuleSpec {
        rule_id: "network-local-http",
        severity: FindingSeverity::Low,
        message: "Skill content references a local HTTP endpoint.",
        remediation: "Confirm the local endpoint is expected for this skill.",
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
