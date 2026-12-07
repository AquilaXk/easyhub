//! Clean-room Gitea / Forgejo [`ForgeAdapter`] backed by the `tea` CLI through [`ForgeCliRunner`].

use std::path::Path;
use std::sync::Arc;

use async_trait::async_trait;
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use crate::error::ScmFailure;
use crate::forge::ChangeRequestState;
use crate::forge::ChangeRequestSummary;
use crate::forge::CheckSummary;
use crate::forge::CreateChangeRequestInput;
use crate::forge::ForgeAdapter;
use crate::forge::ForgeCliCommand;
use crate::forge::ForgeCliRunner;
use crate::forge::ForgeKind;
use crate::forge::GITEA_DOMAIN;
use crate::forge::MAX_FORGE_TEXT_BYTES;
use crate::forge::MergeMethod;
use crate::forge::RemoteRepoRef;
use crate::forge::clamp_list_limit;
use crate::forge::parse_bounded_json;
use crate::forge::run_checked_output;
use crate::forge::truncate_text;
use crate::forge::validate_branch_name;
use crate::forge::validate_change_request_number;
use crate::forge::validate_create_input;
use crate::forge::validate_remote_ref;
use crate::forge::validate_web_url;

/// Gitea and Forgejo forge adapter running `tea` non-interactively with strict output validation.
pub struct GiteaForgeAdapter {
    runner: Arc<dyn ForgeCliRunner>,
    program: String,
}

impl GiteaForgeAdapter {
    pub fn new(runner: Arc<dyn ForgeCliRunner>) -> Self {
        Self { runner, program: "tea".into() }
    }

    pub fn with_program(runner: Arc<dyn ForgeCliRunner>, program: impl Into<String>) -> Self {
        Self { runner, program: program.into() }
    }

    async fn run_tea(&self, remote: &RemoteRepoRef, cwd: &Path, cancel: &CancellationToken, args: Vec<String>, mutation: bool) -> Result<String, ScmFailure> {
        validate_remote_ref(remote, false)?;
        let cmd = ForgeCliCommand {
            program: self.program.clone(),
            args,
            env_set: vec![
                ("NO_COLOR".into(), "1".into()),
                ("CLICOLOR".into(), "0".into()),
                ("GIT_TERMINAL_PROMPT".into(), "0".into()),
                ("GITEA_HOST".into(), remote.host.clone()),
            ],
            mutation,
        };
        let output = self.runner.run(&cmd, cwd, cancel).await?;
        run_checked_output(output, GITEA_DOMAIN, mutation)
    }
}

fn parse_gitea_pr(record: &Value) -> Result<ChangeRequestSummary, ScmFailure> {
    if !record.is_object() {
        return Err(ScmFailure::Command { domain: GITEA_DOMAIN, text: "Gitea/Forgejo pull request record must be a JSON object.".into() });
    }
    let number = record
        .get("index")
        .or_else(|| record.get("number"))
        .and_then(Value::as_u64)
        .ok_or_else(|| ScmFailure::Command { domain: GITEA_DOMAIN, text: "Gitea/Forgejo pull request record is missing index/number.".into() })?;
    let number = validate_change_request_number(number)?;
    let url = validate_web_url(record.get("html_url").or_else(|| record.get("url")).and_then(Value::as_str).unwrap_or(""), GITEA_DOMAIN)?;
    let merged =
        record.get("merged").and_then(Value::as_bool).unwrap_or(false) || record.get("merged_at").is_some_and(|v| !v.is_null() && v.as_str() != Some(""));
    let draft = record.get("draft").and_then(Value::as_bool).unwrap_or(false);
    let raw_state = record.get("state").and_then(Value::as_str).unwrap_or("open").to_ascii_lowercase();
    let state = if merged {
        ChangeRequestState::Merged
    } else {
        match raw_state.as_str() {
            "open" => ChangeRequestState::Open { draft },
            "closed" => ChangeRequestState::Closed,
            "merged" => ChangeRequestState::Merged,
            _ => return Err(ScmFailure::Command { domain: GITEA_DOMAIN, text: format!("Gitea/Forgejo returned unrecognized PR state '{raw_state}'.") }),
        }
    };
    let head_ref = record.pointer("/head/ref").or_else(|| record.get("head_branch")).and_then(Value::as_str).unwrap_or("");
    let base_ref = record.pointer("/base/ref").or_else(|| record.get("base_branch")).and_then(Value::as_str).unwrap_or("");
    let head_sha = record.pointer("/head/sha").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned);
    let author =
        record.pointer("/user/login").or_else(|| record.pointer("/poster/login")).or_else(|| record.get("author")).and_then(Value::as_str).unwrap_or("");
    Ok(ChangeRequestSummary {
        forge: ForgeKind::Gitea,
        number,
        title: truncate_text(record.get("title").and_then(Value::as_str).unwrap_or(""), MAX_FORGE_TEXT_BYTES),
        author: truncate_text(author, MAX_FORGE_TEXT_BYTES),
        head_ref: truncate_text(head_ref, MAX_FORGE_TEXT_BYTES),
        head_sha,
        base_ref: truncate_text(base_ref, MAX_FORGE_TEXT_BYTES),
        state,
        url,
        updated_at: truncate_text(record.get("updated_at").and_then(Value::as_str).unwrap_or(""), 128),
        review_decision: String::new(),
        checks: CheckSummary::default(),
    })
}

#[async_trait]
impl ForgeAdapter for GiteaForgeAdapter {
    fn kind(&self) -> ForgeKind {
        ForgeKind::Gitea
    }

    async fn default_branch(&self, remote: &RemoteRepoRef, cwd: &Path, cancel: &CancellationToken) -> Result<String, ScmFailure> {
        let raw = self
            .run_tea(remote, cwd, cancel, vec!["repos".into(), "ls".into(), "--repo".into(), remote.slug(), "--output".into(), "json".into()], false)
            .await?;
        let parsed = parse_bounded_json(&raw, GITEA_DOMAIN)?;
        let slug = remote.slug();
        let obj = match parsed.as_array() {
            Some(arr) => arr
                .iter()
                .find(|entry| entry.get("full_name").and_then(Value::as_str).is_some_and(|name| name.eq_ignore_ascii_case(&slug)))
                .or_else(|| (arr.len() == 1).then(|| &arr[0]))
                .ok_or_else(|| ScmFailure::Command { domain: GITEA_DOMAIN, text: format!("Gitea/Forgejo did not return metadata for '{slug}'.") })?,
            None => &parsed,
        };
        let branch = obj.get("default_branch").and_then(Value::as_str).unwrap_or("");
        validate_branch_name(branch, "defaultBranch")
    }

    async fn list_open(&self, remote: &RemoteRepoRef, cwd: &Path, cancel: &CancellationToken, limit: usize) -> Result<Vec<ChangeRequestSummary>, ScmFailure> {
        let limit = clamp_list_limit(limit)?;
        let raw = self
            .run_tea(
                remote,
                cwd,
                cancel,
                vec![
                    "pulls".into(),
                    "list".into(),
                    "--repo".into(),
                    remote.slug(),
                    "--state".into(),
                    "open".into(),
                    "--limit".into(),
                    limit.to_string(),
                    "--output".into(),
                    "json".into(),
                ],
                false,
            )
            .await?;
        let parsed = parse_bounded_json(&raw, GITEA_DOMAIN)?;
        let rows =
            parsed.as_array().ok_or_else(|| ScmFailure::Command { domain: GITEA_DOMAIN, text: "Gitea/Forgejo pulls list did not return an array.".into() })?;
        rows.iter().take(limit).map(parse_gitea_pr).collect()
    }

    async fn view(&self, remote: &RemoteRepoRef, cwd: &Path, cancel: &CancellationToken, number: u64) -> Result<ChangeRequestSummary, ScmFailure> {
        let number = validate_change_request_number(number)?.to_string();
        let raw =
            self.run_tea(remote, cwd, cancel, vec!["pulls".into(), number, "--repo".into(), remote.slug(), "--output".into(), "json".into()], false).await?;
        let parsed = parse_bounded_json(&raw, GITEA_DOMAIN)?;
        parse_gitea_pr(&parsed)
    }

    async fn create(
        &self,
        remote: &RemoteRepoRef,
        cwd: &Path,
        cancel: &CancellationToken,
        input: &CreateChangeRequestInput,
    ) -> Result<ChangeRequestSummary, ScmFailure> {
        let valid = validate_create_input(input)?;
        let title = if valid.draft && !valid.title.starts_with("WIP:") { format!("WIP: {}", valid.title) } else { valid.title };
        let args = vec![
            "pulls".into(),
            "create".into(),
            "--repo".into(),
            remote.slug(),
            "--base".into(),
            valid.base,
            "--head".into(),
            valid.head,
            "--title".into(),
            title,
            "--description".into(),
            valid.body,
            "--output".into(),
            "json".into(),
        ];
        let raw = self.run_tea(remote, cwd, cancel, args, true).await?;
        let parsed = parse_bounded_json(&raw, GITEA_DOMAIN)?;
        parse_gitea_pr(&parsed)
    }

    async fn merge(&self, remote: &RemoteRepoRef, cwd: &Path, cancel: &CancellationToken, number: u64, method: MergeMethod) -> Result<String, ScmFailure> {
        let number = validate_change_request_number(number)?.to_string();
        let style = match method {
            MergeMethod::Merge => "merge",
            MergeMethod::Squash => "squash",
            MergeMethod::Rebase => "rebase",
        };
        self.run_tea(remote, cwd, cancel, vec!["pulls".into(), "merge".into(), number, "--repo".into(), remote.slug(), "--style".into(), style.into()], true)
            .await
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::sync::Mutex;

    use serde_json::json;

    use super::*;
    use crate::forge::ForgeCliOutput;

    struct ScriptedCli {
        replies: Mutex<VecDeque<ForgeCliOutput>>,
        seen: Mutex<Vec<ForgeCliCommand>>,
    }

    impl ScriptedCli {
        fn new(replies: Vec<ForgeCliOutput>) -> Arc<Self> {
            Arc::new(Self { replies: Mutex::new(replies.into()), seen: Mutex::new(Vec::new()) })
        }
    }

    #[async_trait]
    impl ForgeCliRunner for ScriptedCli {
        async fn run(&self, command: &ForgeCliCommand, _cwd: &Path, _cancel: &CancellationToken) -> Result<ForgeCliOutput, ScmFailure> {
            self.seen.lock().unwrap().push(command.clone());
            Ok(self.replies.lock().unwrap().pop_front().unwrap_or(ForgeCliOutput { code: Some(1), stdout: String::new(), stderr: "no reply".into() }))
        }
    }

    fn remote() -> RemoteRepoRef {
        RemoteRepoRef { host: "codeberg.org".into(), owner: "alice".into(), repo: "demo".into() }
    }

    #[tokio::test]
    async fn lists_creates_and_merges_gitea_forgejo_prs() {
        let pr = json!({
            "index": 15,
            "title": "Fix parser",
            "user": { "login": "alice" },
            "head": { "ref": "fix/parser", "sha": "0123456789abcdef0123456789abcdef01234567" },
            "base": { "ref": "main" },
            "draft": false,
            "merged": false,
            "state": "open",
            "html_url": "https://codeberg.org/alice/demo/pulls/15",
            "updated_at": "2026-12-07T00:00:00Z"
        });
        let cli = ScriptedCli::new(vec![
            ForgeCliOutput { code: Some(0), stdout: json!([pr]).to_string(), stderr: String::new() },
            ForgeCliOutput { code: Some(0), stdout: "Merged #15".into(), stderr: String::new() },
        ]);
        let adapter = GiteaForgeAdapter::new(cli.clone());
        let list = adapter.list_open(&remote(), Path::new("/tmp"), &CancellationToken::new(), 10).await.unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].forge, ForgeKind::Gitea);
        assert_eq!(list[0].number, 15);
        assert_eq!(list[0].head_sha.as_deref(), Some("0123456789abcdef0123456789abcdef01234567"));

        let out = adapter.merge(&remote(), Path::new("/tmp"), &CancellationToken::new(), 15, MergeMethod::Rebase).await.unwrap();
        assert_eq!(out, "Merged #15");
        assert!(cli.seen.lock().unwrap()[1].args.windows(2).any(|w| w == ["--style", "rebase"]));
    }

    #[tokio::test]
    async fn rejects_flag_injection_in_create_and_invalid_state() {
        let cli = ScriptedCli::new(vec![]);
        let adapter = GiteaForgeAdapter::new(cli);
        let bad_input = CreateChangeRequestInput { base: "main".into(), head: "--evil".into(), title: "Test".into(), body: String::new(), draft: false };
        assert!(adapter.create(&remote(), Path::new("/tmp"), &CancellationToken::new(), &bad_input).await.is_err());

        let bad_state = json!({
            "index": 1,
            "title": "X",
            "state": "unknown-status",
            "html_url": "https://codeberg.org/alice/demo/pulls/1"
        });
        let cli = ScriptedCli::new(vec![ForgeCliOutput { code: Some(0), stdout: bad_state.to_string(), stderr: String::new() }]);
        let adapter = GiteaForgeAdapter::new(cli);
        assert!(adapter.view(&remote(), Path::new("/tmp"), &CancellationToken::new(), 1).await.is_err());

        // Multi-repo response selects the matching full_name rather than blindly grabbing index 0.
        let repos = json!([
            { "full_name": "other/repo", "default_branch": "wrong" },
            { "full_name": "alice/demo", "default_branch": "develop" }
        ]);
        let cli = ScriptedCli::new(vec![ForgeCliOutput { code: Some(0), stdout: repos.to_string(), stderr: String::new() }]);
        let adapter = GiteaForgeAdapter::new(cli);
        assert_eq!(adapter.default_branch(&remote(), Path::new("/tmp"), &CancellationToken::new()).await.unwrap(), "develop");

        let bad_remote = RemoteRepoRef { host: "-evil".into(), owner: "alice".into(), repo: "demo".into() };
        assert!(adapter.default_branch(&bad_remote, Path::new("/tmp"), &CancellationToken::new()).await.is_err());
    }
}
