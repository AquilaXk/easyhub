//! Clean-room GitLab [`ForgeAdapter`] backed by the `glab` CLI through [`ForgeCliRunner`].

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
use crate::forge::GITLAB_DOMAIN;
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
use crate::forge::validate_web_url;

/// GitLab adapter running `glab` non-interactively with strict output validation.
pub struct GitLabForgeAdapter {
    runner: Arc<dyn ForgeCliRunner>,
    program: String,
}

impl GitLabForgeAdapter {
    pub fn new(runner: Arc<dyn ForgeCliRunner>) -> Self {
        Self { runner, program: "glab".into() }
    }

    pub fn with_program(runner: Arc<dyn ForgeCliRunner>, program: impl Into<String>) -> Self {
        Self { runner, program: program.into() }
    }

    async fn run_glab(&self, remote: &RemoteRepoRef, cwd: &Path, cancel: &CancellationToken, args: Vec<String>, mutation: bool) -> Result<String, ScmFailure> {
        let cmd = ForgeCliCommand {
            program: self.program.clone(),
            args,
            env_set: vec![
                ("NO_COLOR".into(), "1".into()),
                ("CLICOLOR".into(), "0".into()),
                ("GLAB_CHECK_UPDATE".into(), "0".into()),
                ("GIT_TERMINAL_PROMPT".into(), "0".into()),
                ("GITLAB_HOST".into(), remote.host.clone()),
            ],
            mutation,
        };
        let output = self.runner.run(&cmd, cwd, cancel).await?;
        run_checked_output(output, GITLAB_DOMAIN, mutation)
    }
}

fn summarize_gitlab_pipeline(record: &Value) -> CheckSummary {
    let status = record.pointer("/head_pipeline/status").or_else(|| record.pointer("/pipeline/status")).and_then(Value::as_str).map(str::to_ascii_lowercase);
    let Some(status) = status else {
        return CheckSummary::default();
    };
    match status.as_str() {
        "success" | "skipped" => CheckSummary { total: 1, passing: 1, failing: 0, pending: 0 },
        "failed" | "canceled" | "cancelled" => CheckSummary { total: 1, passing: 0, failing: 1, pending: 0 },
        _ => CheckSummary { total: 1, passing: 0, failing: 0, pending: 1 },
    }
}

fn parse_gitlab_mr(record: &Value) -> Result<ChangeRequestSummary, ScmFailure> {
    if !record.is_object() {
        return Err(ScmFailure::Command { domain: GITLAB_DOMAIN, text: "GitLab merge request record must be a JSON object.".into() });
    }
    let number = record
        .get("iid")
        .or_else(|| record.get("number"))
        .and_then(Value::as_u64)
        .ok_or_else(|| ScmFailure::Command { domain: GITLAB_DOMAIN, text: "GitLab merge request record is missing iid.".into() })?;
    let number = validate_change_request_number(number)?;
    let url = validate_web_url(record.get("web_url").or_else(|| record.get("url")).and_then(Value::as_str).unwrap_or(""), GITLAB_DOMAIN)?;
    let draft = record.get("draft").and_then(Value::as_bool).or_else(|| record.get("work_in_progress").and_then(Value::as_bool)).unwrap_or(false);
    let raw_state = record.get("state").and_then(Value::as_str).unwrap_or("opened").to_ascii_lowercase();
    let state = match raw_state.as_str() {
        "opened" | "open" => ChangeRequestState::Open { draft },
        "merged" => ChangeRequestState::Merged,
        "closed" | "locked" => ChangeRequestState::Closed,
        _ => return Err(ScmFailure::Command { domain: GITLAB_DOMAIN, text: format!("GitLab returned unrecognized MR state '{raw_state}'.") }),
    };
    let head_sha =
        record.get("sha").or_else(|| record.pointer("/diff_refs/head_sha")).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned);
    let author = record.pointer("/author/username").or_else(|| record.pointer("/author/name")).and_then(Value::as_str).unwrap_or("");
    Ok(ChangeRequestSummary {
        forge: ForgeKind::GitLab,
        number,
        title: truncate_text(record.get("title").and_then(Value::as_str).unwrap_or(""), MAX_FORGE_TEXT_BYTES),
        author: truncate_text(author, MAX_FORGE_TEXT_BYTES),
        head_ref: truncate_text(record.get("source_branch").and_then(Value::as_str).unwrap_or(""), MAX_FORGE_TEXT_BYTES),
        head_sha,
        base_ref: truncate_text(record.get("target_branch").and_then(Value::as_str).unwrap_or(""), MAX_FORGE_TEXT_BYTES),
        state,
        url,
        updated_at: truncate_text(record.get("updated_at").and_then(Value::as_str).unwrap_or(""), 128),
        review_decision: truncate_text(record.get("detailed_merge_status").and_then(Value::as_str).unwrap_or(""), 64),
        checks: summarize_gitlab_pipeline(record),
    })
}

#[async_trait]
impl ForgeAdapter for GitLabForgeAdapter {
    fn kind(&self) -> ForgeKind {
        ForgeKind::GitLab
    }

    async fn default_branch(&self, remote: &RemoteRepoRef, cwd: &Path, cancel: &CancellationToken) -> Result<String, ScmFailure> {
        let raw = self.run_glab(remote, cwd, cancel, vec!["repo".into(), "view".into(), remote.slug(), "-F".into(), "json".into()], false).await?;
        let parsed = parse_bounded_json(&raw, GITLAB_DOMAIN)?;
        let branch = parsed.get("default_branch").and_then(Value::as_str).unwrap_or("");
        validate_branch_name(branch, "defaultBranch")
    }

    async fn list_open(&self, remote: &RemoteRepoRef, cwd: &Path, cancel: &CancellationToken, limit: usize) -> Result<Vec<ChangeRequestSummary>, ScmFailure> {
        let limit = clamp_list_limit(limit)?;
        let raw = self
            .run_glab(
                remote,
                cwd,
                cancel,
                vec!["mr".into(), "list".into(), "-R".into(), remote.slug(), "--per-page".into(), limit.to_string(), "-F".into(), "json".into()],
                false,
            )
            .await?;
        let parsed = parse_bounded_json(&raw, GITLAB_DOMAIN)?;
        let rows = parsed.as_array().ok_or_else(|| ScmFailure::Command { domain: GITLAB_DOMAIN, text: "GitLab mr list did not return an array.".into() })?;
        rows.iter().take(limit).map(parse_gitlab_mr).collect()
    }

    async fn view(&self, remote: &RemoteRepoRef, cwd: &Path, cancel: &CancellationToken, number: u64) -> Result<ChangeRequestSummary, ScmFailure> {
        let number = validate_change_request_number(number)?.to_string();
        let raw =
            self.run_glab(remote, cwd, cancel, vec!["mr".into(), "view".into(), number, "-R".into(), remote.slug(), "-F".into(), "json".into()], false).await?;
        let parsed = parse_bounded_json(&raw, GITLAB_DOMAIN)?;
        parse_gitlab_mr(&parsed)
    }

    async fn create(
        &self,
        remote: &RemoteRepoRef,
        cwd: &Path,
        cancel: &CancellationToken,
        input: &CreateChangeRequestInput,
    ) -> Result<ChangeRequestSummary, ScmFailure> {
        let valid = validate_create_input(input)?;
        let mut args = vec![
            "mr".into(),
            "create".into(),
            "-R".into(),
            remote.slug(),
            "--source-branch".into(),
            valid.head,
            "--target-branch".into(),
            valid.base,
            "--title".into(),
            valid.title,
            "--description".into(),
            valid.body,
            "--yes".into(),
        ];
        if valid.draft {
            args.push("--draft".into());
        }
        let output = self.run_glab(remote, cwd, cancel, args, true).await?;
        let number = output
            .find("/merge_requests/")
            .map(|at| output[at + 16..].chars().take_while(char::is_ascii_digit).collect::<String>())
            .and_then(|digits| digits.parse::<u64>().ok())
            .ok_or_else(|| ScmFailure::Command { domain: GITLAB_DOMAIN, text: "GitLab mr create did not return a merge request URL.".into() })?;
        self.view(remote, cwd, cancel, number).await
    }

    async fn merge(&self, remote: &RemoteRepoRef, cwd: &Path, cancel: &CancellationToken, number: u64, method: MergeMethod) -> Result<String, ScmFailure> {
        let number = validate_change_request_number(number)?.to_string();
        let mut args = vec!["mr".into(), "merge".into(), number, "-R".into(), remote.slug(), "--yes".into()];
        match method {
            MergeMethod::Merge => {}
            MergeMethod::Squash => args.push("--squash".into()),
            MergeMethod::Rebase => args.push("--rebase".into()),
        }
        self.run_glab(remote, cwd, cancel, args, true).await
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::sync::Mutex;

    use serde_json::json;

    use super::*;
    use crate::forge::ForgeCliOutput;
    use crate::forge::MAX_FORGE_RESPONSE_BYTES;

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
        RemoteRepoRef { host: "gitlab.example.com".into(), owner: "org/sub".into(), repo: "app".into() }
    }

    #[tokio::test]
    async fn lists_views_and_merges_gitlab_mrs_with_host_env() {
        let mr = json!({
            "iid": 7,
            "title": "Add widget",
            "author": { "username": "bob" },
            "source_branch": "feat/widget",
            "target_branch": "main",
            "sha": "0123456789abcdef0123456789abcdef01234567",
            "draft": true,
            "state": "opened",
            "web_url": "https://gitlab.example.com/org/sub/app/-/merge_requests/7",
            "updated_at": "2026-12-07T00:00:00Z",
            "head_pipeline": { "status": "success" }
        });
        let cli = ScriptedCli::new(vec![
            ForgeCliOutput { code: Some(0), stdout: json!([mr]).to_string(), stderr: String::new() },
            ForgeCliOutput { code: Some(0), stdout: "Merged".into(), stderr: String::new() },
        ]);
        let adapter = GitLabForgeAdapter::new(cli.clone());
        let list = adapter.list_open(&remote(), Path::new("/tmp"), &CancellationToken::new(), 20).await.unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].forge, ForgeKind::GitLab);
        assert_eq!(list[0].number, 7);
        assert_eq!(list[0].state, ChangeRequestState::Open { draft: true });
        assert_eq!(list[0].checks, CheckSummary { total: 1, passing: 1, failing: 0, pending: 0 });
        assert!(cli.seen.lock().unwrap()[0].env_set.contains(&("GITLAB_HOST".into(), "gitlab.example.com".into())));

        let merged = adapter.merge(&remote(), Path::new("/tmp"), &CancellationToken::new(), 7, MergeMethod::Squash).await.unwrap();
        assert_eq!(merged, "Merged");
        assert!(cli.seen.lock().unwrap()[1].args.contains(&"--squash".to_owned()));
    }

    #[tokio::test]
    async fn rejects_oversized_response_and_unsafe_web_url() {
        let huge = " ".repeat(MAX_FORGE_RESPONSE_BYTES + 1);
        let cli = ScriptedCli::new(vec![ForgeCliOutput { code: Some(0), stdout: huge, stderr: String::new() }]);
        let adapter = GitLabForgeAdapter::new(cli);
        assert!(adapter.list_open(&remote(), Path::new("/tmp"), &CancellationToken::new(), 10).await.is_err());

        let evil = json!({
            "iid": 9,
            "title": "Bad",
            "state": "opened",
            "web_url": "file:///etc/passwd"
        });
        let cli = ScriptedCli::new(vec![ForgeCliOutput { code: Some(0), stdout: evil.to_string(), stderr: String::new() }]);
        let adapter = GitLabForgeAdapter::new(cli);
        assert!(adapter.view(&remote(), Path::new("/tmp"), &CancellationToken::new(), 9).await.is_err());
    }
}
