//! Multi-forge abstraction (`ForgeAdapter` + host matcher registry) for GitHub (`gh`),
//! GitLab (`glab`), and Gitea/Forgejo (`tea`).
//!
//! All untrusted remote URLs, CLI outputs, web URLs, and pagination cursors are validated
//! fail-closed with explicit size, count, and format bounds.

pub mod gitea;
pub mod github;
pub mod gitlab;

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use serde::Deserialize;
use serde::Serialize;
use serde_json::Value;
use tokio_util::sync::CancellationToken;
use url::Url;

use crate::error::ScmFailure;
use crate::error::scrub_credentials;
use crate::exec::Exec;
use crate::exec::ExecSpec;

pub const FORGE_DOMAIN: &str = "forge";
pub const GITLAB_DOMAIN: &str = "gitlab";
pub const GITEA_DOMAIN: &str = "gitea";

// WHY: Reject abnormally long git remote URLs before parsing.
pub const MAX_REMOTE_URL_BYTES: usize = 2_048;
// WHY: Cap raw JSON/text CLI payloads before parsing to prevent memory spikes from untrusted forge output.
pub const MAX_FORGE_RESPONSE_BYTES: usize = 4 * 1024 * 1024;
// WHY: Cap web URLs returned by forge adapters.
pub const MAX_FORGE_URL_BYTES: usize = 2_048;
// WHY: Cap single-line metadata fields (titles, refs, authors).
pub const MAX_FORGE_TEXT_BYTES: usize = 1_024;
// WHY: Match `gh::pr::create_args` upper bound on change-request body text.
pub const MAX_FORGE_BODY_BYTES: usize = 100_000;
// WHY: Match `gh::pr::required_number` PR/MR upper bound.
pub const MAX_CHANGE_REQUEST_NUMBER: u64 = 10_000_000;
// WHY: Bound per-call list sizes across adapters.
pub const MAX_FORGE_LIST_LIMIT: usize = 200;
// WHY: Bound custom host matcher rules in `ForgeRegistry`.
pub const MAX_HOST_RULES: usize = 128;
// WHY: Bound CLI invocation runtime for GitLab/Gitea commands (matching `gh`).
pub const FORGE_RUN_LIMIT: Duration = Duration::from_secs(120);
// WHY: Bound error diagnostics surfaced to callers.
const DIAGNOSTIC_CHARS: usize = 12_000;

/// Supported git hosting forge families.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ForgeKind {
    GitHub,
    GitLab,
    Gitea,
}

impl ForgeKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::GitHub => "github",
            Self::GitLab => "gitlab",
            Self::Gitea => "gitea",
        }
    }

    pub fn domain(self) -> &'static str {
        match self {
            Self::GitHub => crate::error::GITHUB_DOMAIN,
            Self::GitLab => GITLAB_DOMAIN,
            Self::Gitea => GITEA_DOMAIN,
        }
    }
}

/// Host matching rule for [`ForgeRegistry`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HostMatcher {
    /// Matches one exact lowercased hostname (e.g. `"git.corp.example"`).
    Exact(String),
    /// Matches a subdomain suffix (e.g. `".ghe.example"` matches `"team.ghe.example"`).
    Suffix(String),
}

impl HostMatcher {
    pub fn exact(host: &str) -> Result<Self, ScmFailure> {
        Ok(Self::Exact(normalize_host(host)?))
    }

    pub fn suffix(domain: &str) -> Result<Self, ScmFailure> {
        let stripped = domain.trim().trim_start_matches('.');
        let normalized = normalize_host(stripped)?;
        Ok(Self::Suffix(format!(".{normalized}")))
    }

    fn matches(&self, host: &str) -> Option<(u8, usize)> {
        match self {
            Self::Exact(target) if host == target => Some((2, target.len())),
            Self::Suffix(suffix) if host.ends_with(suffix) && host.len() > suffix.len() => Some((1, suffix.len())),
            Self::Exact(_) | Self::Suffix(_) => None,
        }
    }
}

/// Parsed git remote repository target (credentials stripped).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemoteRepoRef {
    pub host: String,
    pub owner: String,
    pub repo: String,
}

impl RemoteRepoRef {
    pub fn slug(&self) -> String {
        format!("{}/{}", self.owner, self.repo)
    }
}

/// Explicit FSM for a pull/merge request's lifecycle state.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum ChangeRequestState {
    Open { draft: bool },
    Closed,
    Merged,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CheckSummary {
    pub total: u32,
    pub passing: u32,
    pub failing: u32,
    pub pending: u32,
}

/// Normalized pull/merge request representation shared across GitHub, GitLab, and Gitea/Forgejo.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangeRequestSummary {
    pub forge: ForgeKind,
    pub number: u64,
    pub title: String,
    pub author: String,
    pub head_ref: String,
    pub head_sha: Option<String>,
    pub base_ref: String,
    pub state: ChangeRequestState,
    pub url: String,
    pub updated_at: String,
    pub review_decision: String,
    pub checks: CheckSummary,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CreateChangeRequestInput {
    pub base: String,
    pub head: String,
    pub title: String,
    pub body: String,
    pub draft: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MergeMethod {
    Merge,
    Squash,
    Rebase,
}

impl MergeMethod {
    pub fn parse(raw: &str) -> Result<Self, ScmFailure> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "merge" => Ok(Self::Merge),
            "squash" => Ok(Self::Squash),
            "rebase" => Ok(Self::Rebase),
            _ => Err(ScmFailure::invalid("mergeMethod", "must be one of merge, squash, rebase")),
        }
    }
}

/// Unified forge operations across GitHub, GitLab, and Gitea/Forgejo.
#[async_trait]
pub trait ForgeAdapter: Send + Sync {
    fn kind(&self) -> ForgeKind;

    async fn default_branch(&self, remote: &RemoteRepoRef, cwd: &Path, cancel: &CancellationToken) -> Result<String, ScmFailure>;

    async fn list_open(&self, remote: &RemoteRepoRef, cwd: &Path, cancel: &CancellationToken, limit: usize) -> Result<Vec<ChangeRequestSummary>, ScmFailure>;

    async fn view(&self, remote: &RemoteRepoRef, cwd: &Path, cancel: &CancellationToken, number: u64) -> Result<ChangeRequestSummary, ScmFailure>;

    async fn create(
        &self,
        remote: &RemoteRepoRef,
        cwd: &Path,
        cancel: &CancellationToken,
        input: &CreateChangeRequestInput,
    ) -> Result<ChangeRequestSummary, ScmFailure>;

    async fn merge(&self, remote: &RemoteRepoRef, cwd: &Path, cancel: &CancellationToken, number: u64, method: MergeMethod) -> Result<String, ScmFailure>;
}

/// Output captured from a forge CLI child process (`glab`, `tea`, etc.).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ForgeCliOutput {
    pub code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
}

impl ForgeCliOutput {
    pub fn success(&self) -> bool {
        self.code == Some(0)
    }
}

/// Command specification passed to [`ForgeCliRunner`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForgeCliCommand {
    pub program: String,
    pub args: Vec<String>,
    pub env_set: Vec<(String, String)>,
    pub mutation: bool,
}

/// Runs one forge CLI command (`glab`, `tea`, etc.) through `easyhub-spawn` or a test double.
#[async_trait]
pub trait ForgeCliRunner: Send + Sync {
    async fn run(&self, command: &ForgeCliCommand, cwd: &Path, cancel: &CancellationToken) -> Result<ForgeCliOutput, ScmFailure>;
}

/// Production [`ForgeCliRunner`] backed by [`Exec`] with strict timeout and output byte limits.
pub struct ProcessForgeCli {
    exec: Arc<Exec>,
}

impl ProcessForgeCli {
    pub fn new(exec: Arc<Exec>) -> Self {
        Self { exec }
    }
}

#[async_trait]
impl ForgeCliRunner for ProcessForgeCli {
    async fn run(&self, command: &ForgeCliCommand, cwd: &Path, cancel: &CancellationToken) -> Result<ForgeCliOutput, ScmFailure> {
        let mut spec = ExecSpec::new(command.program.clone(), cwd);
        spec.args = command.args.clone();
        spec.env_set = command.env_set.clone();
        spec.stdin = Some(Vec::new());
        spec.time_limit = Some(FORGE_RUN_LIMIT);
        spec.max_output = MAX_FORGE_RESPONSE_BYTES as u64;
        match self.exec.run(spec, cancel).await {
            Ok(output) => Ok(ForgeCliOutput { code: output.code, stdout: output.stdout_text(), stderr: output.stderr_text() }),
            Err(ScmFailure::Unavailable { .. } | ScmFailure::Spawn { code: "ENOENT", .. }) => {
                Err(ScmFailure::Unavailable { capability: command.program.clone() })
            }
            Err(other) => Err(other),
        }
    }
}

pub(crate) fn bounded_diagnostic(text: &str) -> String {
    scrub_credentials(&text.chars().take(DIAGNOSTIC_CHARS).collect::<String>())
}

pub(crate) fn run_checked_output(output: ForgeCliOutput, domain: &'static str, mutation: bool) -> Result<String, ScmFailure> {
    if output.stdout.len() > MAX_FORGE_RESPONSE_BYTES {
        return Err(ScmFailure::Command { domain, text: format!("Forge CLI output exceeded {MAX_FORGE_RESPONSE_BYTES} bytes.") });
    }
    if output.success() {
        return Ok(output.stdout);
    }
    let detail = if output.stderr.trim().is_empty() { &output.stdout } else { &output.stderr };
    let uncertain = if mutation { " The write was not retried. Check the remote state before trying again." } else { "" };
    Err(ScmFailure::Command { domain, text: format!("{}{uncertain}", bounded_diagnostic(detail)) })
}

pub(crate) fn parse_bounded_json(raw: &str, domain: &'static str) -> Result<Value, ScmFailure> {
    if raw.len() > MAX_FORGE_RESPONSE_BYTES {
        return Err(ScmFailure::Command { domain, text: format!("Forge response exceeded {MAX_FORGE_RESPONSE_BYTES} bytes.") });
    }
    serde_json::from_str(raw).map_err(|_| ScmFailure::Command { domain, text: "Forge returned an unreadable JSON response.".into() })
}

pub(crate) fn normalize_host(raw: &str) -> Result<String, ScmFailure> {
    let trimmed = raw.trim().to_ascii_lowercase();
    if trimmed.is_empty()
        || trimmed.len() > 253
        || trimmed.starts_with('-')
        || trimmed.starts_with('.')
        || trimmed.ends_with('.')
        || trimmed.contains("..")
        || !trimmed.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'-'))
    {
        return Err(ScmFailure::invalid("forge.host", "must be a valid hostname"));
    }
    Ok(trimmed)
}

/// Parses an HTTPS, HTTP, SSH, or SCP-style git remote URL into a validated [`RemoteRepoRef`].
pub fn parse_remote_url(raw: &str) -> Result<RemoteRepoRef, ScmFailure> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_REMOTE_URL_BYTES || trimmed.bytes().any(|b| b.is_ascii_control()) {
        return Err(ScmFailure::invalid("remoteUrl", "is empty, too long, or contains control characters"));
    }

    let (host, path) = if trimmed.contains("://") {
        let parsed = Url::parse(trimmed).map_err(|_| ScmFailure::invalid("remoteUrl", "is not a valid URL"))?;
        if !matches!(parsed.scheme(), "https" | "http" | "ssh") {
            return Err(ScmFailure::invalid("remoteUrl", "scheme must be https, http, or ssh"));
        }
        let host = parsed.host_str().ok_or_else(|| ScmFailure::invalid("remoteUrl", "missing host"))?;
        (normalize_host(host)?, parsed.path().to_owned())
    } else if let Some((left, right)) = trimmed.split_once(':') {
        // SCP-style syntax: `git@github.com:owner/repo.git`
        let host_part = left.rsplit('@').next().unwrap_or(left);
        (normalize_host(host_part)?, right.to_owned())
    } else {
        return Err(ScmFailure::invalid("remoteUrl", "unrecognized git remote format"));
    };

    let clean_path = path.trim_start_matches('/').trim_end_matches('/');
    let clean_path = clean_path.strip_suffix(".git").unwrap_or(clean_path);
    let segments: Vec<&str> = clean_path.split('/').filter(|seg| !seg.is_empty()).collect();
    if segments.len() < 2 || segments.len() > 16 {
        return Err(ScmFailure::invalid("remoteUrl", "must contain owner/repo path segments"));
    }
    for segment in &segments {
        if *segment == "."
            || *segment == ".."
            || segment.starts_with('-')
            || segment.len() > 128
            || segment.bytes().any(|b| b.is_ascii_control() || b.is_ascii_whitespace())
        {
            return Err(ScmFailure::invalid("remoteUrl", "contains invalid repository path segment"));
        }
    }
    let repo = (*segments.last().expect("len >= 2")).to_owned();
    let owner = segments[..segments.len() - 1].join("/");
    Ok(RemoteRepoRef { host, owner, repo })
}

pub(crate) fn validate_web_url(raw: &str, domain: &'static str) -> Result<String, ScmFailure> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_FORGE_URL_BYTES || trimmed.bytes().any(|b| b.is_ascii_control()) {
        return Err(ScmFailure::Command { domain, text: "Forge returned an invalid change-request URL.".into() });
    }
    let parsed = Url::parse(trimmed).map_err(|_| ScmFailure::Command { domain, text: "Forge returned a malformed change-request URL.".into() })?;
    if !matches!(parsed.scheme(), "https" | "http") || parsed.host_str().is_none() || !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(ScmFailure::Command { domain, text: "Forge returned an unsafe change-request URL.".into() });
    }
    Ok(trimmed.to_owned())
}

pub(crate) fn validate_remote_ref(remote: &RemoteRepoRef, allow_nested_owner: bool) -> Result<(), ScmFailure> {
    let _ = normalize_host(&remote.host)?;
    let owner_segments: Vec<&str> = remote.owner.split('/').collect();
    let max_owner_segments = if allow_nested_owner { 15 } else { 1 };
    if owner_segments.is_empty() || owner_segments.len() > max_owner_segments {
        return Err(ScmFailure::invalid("remote.owner", "invalid repository owner"));
    }
    for segment in owner_segments.iter().chain(std::iter::once(&remote.repo.as_str())) {
        if segment.is_empty()
            || *segment == "."
            || *segment == ".."
            || segment.starts_with('-')
            || segment.len() > 128
            || segment.bytes().any(|b| b.is_ascii_control() || b.is_ascii_whitespace() || matches!(b, b'?' | b'#' | b'\\' | b'/'))
        {
            return Err(ScmFailure::invalid("remote", "contains invalid repository path segment"));
        }
    }
    Ok(())
}

pub(crate) fn extract_created_number(output: &str, marker: &str, domain: &'static str) -> Result<u64, ScmFailure> {
    for token in output.split_whitespace().rev() {
        let candidate = token.trim_matches(|c: char| matches!(c, '<' | '>' | '"' | '\'' | '(' | ')' | ',' | ';'));
        if !(candidate.starts_with("https://") || candidate.starts_with("http://")) {
            continue;
        }
        if let Some((_, tail)) = candidate.rsplit_once(marker) {
            let digits: String = tail.chars().take_while(char::is_ascii_digit).collect();
            if let Ok(number) = digits.parse::<u64>()
                && validate_change_request_number(number).is_ok()
            {
                return Ok(number);
            }
        }
    }
    Err(ScmFailure::Command { domain, text: "Forge CLI did not return a valid change-request URL.".into() })
}

pub(crate) fn validate_branch_name(raw: &str, field: &'static str) -> Result<String, ScmFailure> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() > 512
        || trimmed.starts_with('-')
        || trimmed.contains("..")
        || trimmed.bytes().any(|b| b.is_ascii_control() || b.is_ascii_whitespace())
    {
        return Err(ScmFailure::invalid(field, "invalid git branch name"));
    }
    Ok(trimmed.to_owned())
}

pub(crate) fn validate_change_request_number(number: u64) -> Result<u64, ScmFailure> {
    if number == 0 || number > MAX_CHANGE_REQUEST_NUMBER {
        return Err(ScmFailure::invalid("number", "change request number out of range"));
    }
    Ok(number)
}

pub(crate) fn validate_create_input(input: &CreateChangeRequestInput) -> Result<CreateChangeRequestInput, ScmFailure> {
    let base = validate_branch_name(&input.base, "base")?;
    let head = validate_branch_name(&input.head, "head")?;
    if base.eq_ignore_ascii_case(&head) {
        return Err(ScmFailure::invalid("head", "base branch must differ from head branch"));
    }
    let title = input.title.trim();
    if title.is_empty() || title.len() > MAX_FORGE_TEXT_BYTES || title.bytes().any(|b| b.is_ascii_control()) {
        return Err(ScmFailure::invalid("title", "pull/merge request title is invalid"));
    }
    if input.body.len() > MAX_FORGE_BODY_BYTES || input.body.bytes().any(|b| b == 0) {
        return Err(ScmFailure::invalid("body", "pull/merge request body is invalid"));
    }
    Ok(CreateChangeRequestInput { base, head, title: title.to_owned(), body: input.body.clone(), draft: input.draft })
}

pub(crate) fn clamp_list_limit(limit: usize) -> Result<usize, ScmFailure> {
    if limit == 0 || limit > MAX_FORGE_LIST_LIMIT {
        return Err(ScmFailure::invalid("limit", "list limit must be between 1 and 200"));
    }
    Ok(limit)
}

pub(crate) fn truncate_text(raw: &str, max_bytes: usize) -> String {
    let mut out = String::new();
    for ch in raw.chars() {
        if out.len() + ch.len_utf8() > max_bytes {
            break;
        }
        out.push(ch);
    }
    out
}

/// Host matcher registry resolving git remote hosts to registered [`ForgeAdapter`] implementations.
pub struct ForgeRegistry {
    adapters: HashMap<ForgeKind, Arc<dyn ForgeAdapter>>,
    rules: Vec<(HostMatcher, ForgeKind)>,
}

impl Default for ForgeRegistry {
    fn default() -> Self {
        Self::with_default_hosts()
    }
}

impl ForgeRegistry {
    /// Creates a registry pre-populated with canonical public host rules (`github.com`,
    /// `gitlab.com`, `codeberg.org`, `gitea.com`) and no heuristic substring fallbacks.
    pub fn with_default_hosts() -> Self {
        Self {
            adapters: HashMap::new(),
            rules: vec![
                (HostMatcher::Exact("github.com".into()), ForgeKind::GitHub),
                (HostMatcher::Exact("gitlab.com".into()), ForgeKind::GitLab),
                (HostMatcher::Exact("codeberg.org".into()), ForgeKind::Gitea),
                (HostMatcher::Exact("gitea.com".into()), ForgeKind::Gitea),
            ],
        }
    }

    pub fn register_adapter(&mut self, adapter: Arc<dyn ForgeAdapter>) {
        self.adapters.insert(adapter.kind(), adapter);
    }

    pub fn register_host_rule(&mut self, matcher: HostMatcher, kind: ForgeKind) -> Result<(), ScmFailure> {
        if self.rules.len() >= MAX_HOST_RULES {
            return Err(ScmFailure::Command { domain: FORGE_DOMAIN, text: format!("Forge host rule limit ({MAX_HOST_RULES}) exceeded.") });
        }
        let normalized = match matcher {
            HostMatcher::Exact(host) => HostMatcher::exact(&host)?,
            HostMatcher::Suffix(domain) => HostMatcher::suffix(&domain)?,
        };
        self.rules.push((normalized, kind));
        Ok(())
    }

    /// Resolves a hostname to its [`ForgeKind`] using exact-match precedence, then longest suffix.
    pub fn match_host(&self, host: &str) -> Option<ForgeKind> {
        let normalized = normalize_host(host).ok()?;
        self.rules
            .iter()
            .filter_map(|(matcher, kind)| matcher.matches(&normalized).map(|score| (score, *kind)))
            .max_by_key(|(score, _)| *score)
            .map(|(_, kind)| kind)
    }

    pub fn adapter_for_kind(&self, kind: ForgeKind) -> Option<Arc<dyn ForgeAdapter>> {
        self.adapters.get(&kind).cloned()
    }

    /// Parses `remote_url` and resolves both the [`RemoteRepoRef`] and its matching [`ForgeAdapter`].
    pub fn resolve_remote(&self, remote_url: &str) -> Result<(RemoteRepoRef, Arc<dyn ForgeAdapter>), ScmFailure> {
        let remote = parse_remote_url(remote_url)?;
        let kind = self.match_host(&remote.host).ok_or_else(|| ScmFailure::Command {
            domain: FORGE_DOMAIN,
            text: format!("Unsupported git forge host '{}'. Configure an explicit host rule.", remote.host),
        })?;
        let adapter = self
            .adapter_for_kind(kind)
            .ok_or_else(|| ScmFailure::Command { domain: FORGE_DOMAIN, text: format!("No forge adapter is registered for {}.", kind.as_str()) })?;
        Ok((remote, adapter))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_https_ssh_scp_and_nested_gitlab_remotes_and_rejects_malicious_urls() {
        let gh = parse_remote_url("https://github.com/AquilaXk/easyhub.git").unwrap();
        assert_eq!(gh, RemoteRepoRef { host: "github.com".into(), owner: "AquilaXk".into(), repo: "easyhub".into() });

        let gl = parse_remote_url("git@gitlab.com:org/team/sub/project.git").unwrap();
        assert_eq!(gl, RemoteRepoRef { host: "gitlab.com".into(), owner: "org/team/sub".into(), repo: "project".into() });

        let ssh = parse_remote_url("ssh://git@codeberg.org:2222/alice/demo.git").unwrap();
        assert_eq!(ssh, RemoteRepoRef { host: "codeberg.org".into(), owner: "alice".into(), repo: "demo".into() });

        // Rejects dangerous schemes, traversal, flag injection, control chars, and oversized URLs.
        assert!(parse_remote_url("file:///etc/passwd").is_err());
        assert!(parse_remote_url("javascript:alert(1)").is_err());
        assert!(parse_remote_url("https://github.com/org/../secret").is_err());
        assert!(parse_remote_url("https://github.com/-bad/repo").is_err());
        assert!(parse_remote_url("https://github.com/a/b\n").is_ok()); // trimmed trailing newline is ok
        assert!(parse_remote_url("https://github.com/a/\nb").is_err());
        assert!(parse_remote_url(&format!("https://github.com/a/{}", "x".repeat(MAX_REMOTE_URL_BYTES))).is_err());
    }

    #[test]
    fn registry_uses_exact_and_suffix_host_rules_without_substring_guessing() {
        let mut reg = ForgeRegistry::with_default_hosts();
        assert_eq!(reg.match_host("github.com"), Some(ForgeKind::GitHub));
        assert_eq!(reg.match_host("gitlab.com"), Some(ForgeKind::GitLab));
        assert_eq!(reg.match_host("codeberg.org"), Some(ForgeKind::Gitea));
        // Must fail closed instead of guessing via `/gitlab/i` regex!
        assert_eq!(reg.match_host("not-gitlab.evil.example"), None);

        reg.register_host_rule(HostMatcher::suffix("corp.example").unwrap(), ForgeKind::GitLab).unwrap();
        reg.register_host_rule(HostMatcher::Exact("GH.CORP.EXAMPLE".into()), ForgeKind::GitHub).unwrap();
        assert_eq!(reg.match_host("git.corp.example"), Some(ForgeKind::GitLab));
        assert_eq!(reg.match_host("gh.corp.example"), Some(ForgeKind::GitHub));
        assert!(reg.register_host_rule(HostMatcher::Exact("-invalid".into()), ForgeKind::GitHub).is_err());

        // Web URLs with embedded credentials are rejected fail-closed.
        assert!(validate_web_url("https://user:pass@github.com/org/repo/pull/1", FORGE_DOMAIN).is_err());
        assert_eq!(extract_created_number("Note: /pull/draft\nCreated: https://github.com/org/repo/pull/42\n", "/pull/", FORGE_DOMAIN).unwrap(), 42);
    }
}
