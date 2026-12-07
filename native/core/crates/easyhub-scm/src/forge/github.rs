//! GitHub [`ForgeAdapter`] over [`GhClient`] plus bounded `gh api graphql` batch polling
//! with cursor-cycle detection and page/entry caps.

use std::collections::HashSet;
use std::path::Path;
use std::sync::Arc;

use async_trait::async_trait;
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use crate::error::GITHUB_DOMAIN;
use crate::error::ScmFailure;
use crate::forge::ChangeRequestState;
use crate::forge::ChangeRequestSummary;
use crate::forge::CheckSummary;
use crate::forge::CreateChangeRequestInput;
use crate::forge::ForgeAdapter;
use crate::forge::ForgeKind;
use crate::forge::MAX_FORGE_TEXT_BYTES;
use crate::forge::MergeMethod;
use crate::forge::RemoteRepoRef;
use crate::forge::clamp_list_limit;
use crate::forge::extract_created_number;
use crate::forge::parse_bounded_json;
use crate::forge::truncate_text;
use crate::forge::validate_branch_name;
use crate::forge::validate_change_request_number;
use crate::forge::validate_create_input;
use crate::forge::validate_remote_ref;
use crate::forge::validate_web_url;
use crate::gh::client::GhClient;

// WHY: Bound GraphQL pagination loops so a malicious or broken server cannot cause infinite polling.
pub const MAX_GRAPHQL_PAGES: usize = 20;
// WHY: GitHub GraphQL caps connection `first` at 100 nodes per page.
pub const MAX_GRAPHQL_PAGE_SIZE: usize = 100;
// WHY: Cap total PRs returned by a single paginated GraphQL poll.
pub const MAX_GRAPHQL_TOTAL_PRS: usize = 500;
// WHY: Cap aliased `pullRequest(number: ...)` fields per single GraphQL batch query to keep query cost bounded.
pub const MAX_GRAPHQL_BATCH_NODES: usize = 25;
// WHY: Cap total PR numbers accepted by one batch status poll call.
pub const MAX_GRAPHQL_BATCH_TOTAL: usize = 200;

const GH_LIST_FIELDS: &str = "number,title,author,headRefName,headRefOid,baseRefName,isDraft,state,url,updatedAt,reviewDecision,statusCheckRollup";

const OPEN_PRS_GRAPHQL_QUERY: &str = r#"
query($owner: String!, $name: String!, $first: Int!, $after: String) {
  repository(owner: $owner, name: $name) {
    pullRequests(states: [OPEN], first: $first, after: $after, orderBy: { field: UPDATED_AT, direction: DESC }) {
      pageInfo {
        hasNextPage
        endCursor
      }
      nodes {
        number
        title
        isDraft
        state
        url
        updatedAt
        headRefName
        headRefOid
        baseRefName
        reviewDecision
        author { login }
        commits(last: 1) {
          nodes {
            commit {
              statusCheckRollup {
                contexts(first: 50) {
                  nodes {
                    __typename
                    ... on CheckRun { conclusion status }
                    ... on StatusContext { state }
                  }
                }
              }
            }
          }
        }
      }
    }
  }
}
"#;

/// GitHub forge adapter backed by [`GhClient`].
pub struct GitHubForgeAdapter {
    client: Arc<GhClient>,
}

impl GitHubForgeAdapter {
    pub fn new(client: Arc<GhClient>) -> Self {
        Self { client }
    }

    pub fn client(&self) -> &Arc<GhClient> {
        &self.client
    }

    /// Polls all open pull requests of `remote` via paginated `gh api graphql` with strict
    /// cursor-cycle detection and page/entry bounds.
    pub async fn poll_open_prs_graphql(
        &self,
        remote: &RemoteRepoRef,
        cwd: &Path,
        cancel: &CancellationToken,
        page_size: usize,
        max_pages: usize,
        max_entries: usize,
    ) -> Result<Vec<ChangeRequestSummary>, ScmFailure> {
        validate_remote_ref(remote, false)?;
        if page_size == 0 || page_size > MAX_GRAPHQL_PAGE_SIZE {
            return Err(ScmFailure::invalid("pageSize", "must be in 1..=100"));
        }
        if max_pages == 0 || max_pages > MAX_GRAPHQL_PAGES {
            return Err(ScmFailure::invalid("maxPages", "must be in 1..=20"));
        }
        if max_entries == 0 || max_entries > MAX_GRAPHQL_TOTAL_PRS {
            return Err(ScmFailure::invalid("maxEntries", "must be in 1..=500"));
        }

        let mut seen_cursors: HashSet<String> = HashSet::new();
        let mut cursor: Option<String> = None;
        let mut results: Vec<ChangeRequestSummary> = Vec::new();
        let mut seen_numbers: HashSet<u64> = HashSet::new();

        for _page in 0..max_pages {
            let remaining = max_entries.saturating_sub(results.len());
            if remaining == 0 {
                break;
            }
            let first = page_size.min(remaining);
            let owner_arg = format!("owner={}", remote.owner);
            let name_arg = format!("name={}", remote.repo);
            let first_arg = format!("first={first}");
            let query_arg = format!("query={OPEN_PRS_GRAPHQL_QUERY}");
            let mut args = vec!["api", "graphql", "-f", &query_arg, "-f", &owner_arg, "-f", &name_arg, "-F", &first_arg];
            let cursor_arg;
            if let Some(after) = &cursor {
                cursor_arg = format!("after={after}");
                args.push("-f");
                args.push(&cursor_arg);
            }

            let raw = self.client.run_args_for_host(cwd, cancel, &args, Some(remote.host.clone()), false).await?;
            let payload = parse_graphql_payload(&raw)?;
            let prs = payload
                .pointer("/data/repository/pullRequests")
                .ok_or_else(|| ScmFailure::Command { domain: GITHUB_DOMAIN, text: "GitHub GraphQL response is missing repository.pullRequests.".into() })?;
            let nodes = prs
                .get("nodes")
                .and_then(Value::as_array)
                .ok_or_else(|| ScmFailure::Command { domain: GITHUB_DOMAIN, text: "GitHub GraphQL response is missing pullRequests.nodes.".into() })?;
            for node in nodes.iter().take(MAX_GRAPHQL_PAGE_SIZE) {
                if results.len() >= max_entries {
                    break;
                }
                let summary = parse_github_pr_node(node)?;
                if seen_numbers.insert(summary.number) {
                    results.push(summary);
                }
            }

            let page_info = prs.get("pageInfo");
            let has_next = page_info.and_then(|p| p.get("hasNextPage")).and_then(Value::as_bool).unwrap_or(false);
            if !has_next || results.len() >= max_entries {
                break;
            }
            let next_cursor = page_info
                .and_then(|p| p.get("endCursor"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|c| !c.is_empty() && c.len() <= 512 && !c.bytes().any(|b| b.is_ascii_control()))
                .ok_or_else(|| ScmFailure::Command {
                    domain: GITHUB_DOMAIN,
                    text: "GitHub GraphQL pagination reported hasNextPage=true with an invalid endCursor.".into(),
                })?;
            if !seen_cursors.insert(next_cursor.to_owned()) {
                return Err(ScmFailure::Command { domain: GITHUB_DOMAIN, text: "GitHub GraphQL pagination detected a cursor cycle.".into() });
            }
            cursor = Some(next_cursor.to_owned());
        }

        Ok(results)
    }

    /// Watches a batch of specific PR numbers in minimal `gh api graphql` round-trips using aliased
    /// `pullRequest(number: ...)` fields (up to [`MAX_GRAPHQL_BATCH_NODES`] per query).
    pub async fn poll_pr_batch_graphql(
        &self,
        remote: &RemoteRepoRef,
        cwd: &Path,
        cancel: &CancellationToken,
        numbers: &[u64],
    ) -> Result<Vec<ChangeRequestSummary>, ScmFailure> {
        validate_remote_ref(remote, false)?;
        if numbers.is_empty() {
            return Ok(Vec::new());
        }
        if numbers.len() > MAX_GRAPHQL_BATCH_TOTAL {
            return Err(ScmFailure::invalid("numbers", "batch PR watch count exceeds maximum (200)"));
        }
        let mut unique = Vec::with_capacity(numbers.len());
        let mut seen = HashSet::with_capacity(numbers.len());
        for &number in numbers {
            let valid = validate_change_request_number(number)?;
            if seen.insert(valid) {
                unique.push(valid);
            }
        }

        let mut results = Vec::with_capacity(unique.len());
        for chunk in unique.chunks(MAX_GRAPHQL_BATCH_NODES) {
            let mut fields = String::new();
            for (idx, number) in chunk.iter().enumerate() {
                fields.push_str(&format!(
                    "pr_{idx}: pullRequest(number: {number}) {{ number title isDraft state url updatedAt headRefName headRefOid baseRefName reviewDecision author {{ login }} commits(last: 1) {{ nodes {{ commit {{ statusCheckRollup {{ contexts(first: 50) {{ nodes {{ __typename ... on CheckRun {{ conclusion status }} ... on StatusContext {{ state }} }} }} }} }} }} }} }}\n"
                ));
            }
            let query = format!("query($owner: String!, $name: String!) {{ repository(owner: $owner, name: $name) {{ {fields} }} }}");
            let query_arg = format!("query={query}");
            let owner_arg = format!("owner={}", remote.owner);
            let name_arg = format!("name={}", remote.repo);
            let args = ["api", "graphql", "-f", &query_arg, "-f", &owner_arg, "-f", &name_arg];
            let raw = self.client.run_args_for_host(cwd, cancel, &args, Some(remote.host.clone()), false).await?;
            let payload = parse_graphql_payload(&raw)?;
            let repo = payload
                .pointer("/data/repository")
                .and_then(Value::as_object)
                .ok_or_else(|| ScmFailure::Command { domain: GITHUB_DOMAIN, text: "GitHub GraphQL batch response is missing data.repository.".into() })?;
            for idx in 0..chunk.len() {
                let alias = format!("pr_{idx}");
                match repo.get(&alias) {
                    Some(Value::Null) | None => {}
                    Some(node) => results.push(parse_github_pr_node(node)?),
                }
            }
        }
        Ok(results)
    }
}

fn parse_graphql_payload(raw: &str) -> Result<Value, ScmFailure> {
    let payload = parse_bounded_json(raw, GITHUB_DOMAIN)?;
    if let Some(errors) = payload.get("errors").and_then(Value::as_array)
        && !errors.is_empty()
    {
        let first = errors[0].get("message").and_then(Value::as_str).unwrap_or("GraphQL query failed");
        return Err(ScmFailure::Command { domain: GITHUB_DOMAIN, text: truncate_text(first, MAX_FORGE_TEXT_BYTES) });
    }
    Ok(payload)
}

fn summarize_github_checks(node: &Value) -> CheckSummary {
    let rollup_items = node
        .get("statusCheckRollup")
        .and_then(Value::as_array)
        .or_else(|| node.pointer("/commits/nodes/0/commit/statusCheckRollup/contexts/nodes").and_then(Value::as_array));
    let mut summary = CheckSummary::default();
    for item in rollup_items.into_iter().flatten() {
        if !item.is_object() {
            continue;
        }
        let verdict = item
            .get("conclusion")
            .filter(|v| !v.is_null())
            .or_else(|| item.get("state"))
            .or_else(|| item.get("status"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_ascii_uppercase();
        summary.total = summary.total.saturating_add(1);
        if matches!(verdict.as_str(), "SUCCESS" | "NEUTRAL" | "SKIPPED") {
            summary.passing = summary.passing.saturating_add(1);
        } else if matches!(verdict.as_str(), "FAILURE" | "ERROR" | "CANCELLED" | "TIMED_OUT" | "ACTION_REQUIRED" | "STALE") {
            summary.failing = summary.failing.saturating_add(1);
        } else {
            summary.pending = summary.pending.saturating_add(1);
        }
    }
    summary
}

fn parse_github_pr_node(record: &Value) -> Result<ChangeRequestSummary, ScmFailure> {
    if !record.is_object() {
        return Err(ScmFailure::Command { domain: GITHUB_DOMAIN, text: "GitHub PR record must be a JSON object.".into() });
    }
    let number = record
        .get("number")
        .and_then(Value::as_u64)
        .ok_or_else(|| ScmFailure::Command { domain: GITHUB_DOMAIN, text: "GitHub PR record is missing number.".into() })?;
    let number = validate_change_request_number(number)?;
    let url = validate_web_url(record.get("url").and_then(Value::as_str).unwrap_or(""), GITHUB_DOMAIN)?;
    let raw_state = record.get("state").and_then(Value::as_str).unwrap_or("OPEN").to_ascii_uppercase();
    let draft = record.get("isDraft").and_then(Value::as_bool).unwrap_or(false);
    let state = match raw_state.as_str() {
        "OPEN" => ChangeRequestState::Open { draft },
        "MERGED" => ChangeRequestState::Merged,
        "CLOSED" => ChangeRequestState::Closed,
        _ => return Err(ScmFailure::Command { domain: GITHUB_DOMAIN, text: format!("GitHub returned unrecognized PR state '{raw_state}'.") }),
    };
    let head_sha = record.get("headRefOid").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned);
    Ok(ChangeRequestSummary {
        forge: ForgeKind::GitHub,
        number,
        title: truncate_text(record.get("title").and_then(Value::as_str).unwrap_or(""), MAX_FORGE_TEXT_BYTES),
        author: truncate_text(record.pointer("/author/login").and_then(Value::as_str).unwrap_or(""), MAX_FORGE_TEXT_BYTES),
        head_ref: truncate_text(record.get("headRefName").and_then(Value::as_str).unwrap_or(""), MAX_FORGE_TEXT_BYTES),
        head_sha,
        base_ref: truncate_text(record.get("baseRefName").and_then(Value::as_str).unwrap_or(""), MAX_FORGE_TEXT_BYTES),
        state,
        url,
        updated_at: truncate_text(record.get("updatedAt").and_then(Value::as_str).unwrap_or(""), 128),
        review_decision: truncate_text(record.get("reviewDecision").and_then(Value::as_str).unwrap_or(""), 64),
        checks: summarize_github_checks(record),
    })
}

#[async_trait]
impl ForgeAdapter for GitHubForgeAdapter {
    fn kind(&self) -> ForgeKind {
        ForgeKind::GitHub
    }

    async fn default_branch(&self, remote: &RemoteRepoRef, cwd: &Path, cancel: &CancellationToken) -> Result<String, ScmFailure> {
        validate_remote_ref(remote, false)?;
        let slug = remote.slug();
        let raw = self
            .client
            .run_args_for_host(
                cwd,
                cancel,
                &["repo", "view", &slug, "--json", "defaultBranchRef", "--jq", ".defaultBranchRef.name"],
                Some(remote.host.clone()),
                false,
            )
            .await?;
        validate_branch_name(&raw, "defaultBranch")
    }

    async fn list_open(&self, remote: &RemoteRepoRef, cwd: &Path, cancel: &CancellationToken, limit: usize) -> Result<Vec<ChangeRequestSummary>, ScmFailure> {
        validate_remote_ref(remote, false)?;
        let limit = clamp_list_limit(limit)?;
        let slug = remote.slug();
        let limit_str = limit.to_string();
        let raw = self
            .client
            .run_args_for_host(
                cwd,
                cancel,
                &["pr", "list", "--repo", &slug, "--state", "open", "--limit", &limit_str, "--json", GH_LIST_FIELDS],
                Some(remote.host.clone()),
                false,
            )
            .await?;
        let parsed = parse_bounded_json(&raw, GITHUB_DOMAIN)?;
        let rows = parsed.as_array().ok_or_else(|| ScmFailure::Command { domain: GITHUB_DOMAIN, text: "GitHub pr list did not return an array.".into() })?;
        rows.iter().take(limit).map(parse_github_pr_node).collect()
    }

    async fn view(&self, remote: &RemoteRepoRef, cwd: &Path, cancel: &CancellationToken, number: u64) -> Result<ChangeRequestSummary, ScmFailure> {
        validate_remote_ref(remote, false)?;
        let number = validate_change_request_number(number)?.to_string();
        let slug = remote.slug();
        let raw = self
            .client
            .run_args_for_host(cwd, cancel, &["pr", "view", &number, "--repo", &slug, "--json", GH_LIST_FIELDS], Some(remote.host.clone()), false)
            .await?;
        let parsed = parse_bounded_json(&raw, GITHUB_DOMAIN)?;
        parse_github_pr_node(&parsed)
    }

    async fn create(
        &self,
        remote: &RemoteRepoRef,
        cwd: &Path,
        cancel: &CancellationToken,
        input: &CreateChangeRequestInput,
    ) -> Result<ChangeRequestSummary, ScmFailure> {
        validate_remote_ref(remote, false)?;
        let valid = validate_create_input(input)?;
        let slug = remote.slug();
        let mut args = vec!["pr", "create", "--repo", &slug, "--base", &valid.base, "--head", &valid.head, "--title", &valid.title, "--body", &valid.body];
        if valid.draft {
            args.push("--draft");
        }
        let output = self.client.run_args_for_host(cwd, cancel, &args, Some(remote.host.clone()), true).await?;
        let number = extract_created_number(&output, "/pull/", GITHUB_DOMAIN)?;
        self.view(remote, cwd, cancel, number).await
    }

    async fn merge(&self, remote: &RemoteRepoRef, cwd: &Path, cancel: &CancellationToken, number: u64, method: MergeMethod) -> Result<String, ScmFailure> {
        validate_remote_ref(remote, false)?;
        let number = validate_change_request_number(number)?.to_string();
        let slug = remote.slug();
        let flag = match method {
            MergeMethod::Merge => "--merge",
            MergeMethod::Squash => "--squash",
            MergeMethod::Rebase => "--rebase",
        };
        self.client.run_args_for_host(cwd, cancel, &["pr", "merge", &number, "--repo", &slug, flag], Some(remote.host.clone()), true).await
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::sync::Mutex;

    use serde_json::json;

    use super::*;
    use crate::gh::client::GhOutput;
    use crate::gh::client::GhRunner;
    use crate::gh::commands::GhCommand;
    use crate::locks::RepoLocks;

    struct ScriptedGh {
        replies: Mutex<VecDeque<GhOutput>>,
        seen: Mutex<Vec<GhCommand>>,
    }

    impl ScriptedGh {
        fn new(replies: Vec<GhOutput>) -> Arc<Self> {
            Arc::new(Self { replies: Mutex::new(replies.into()), seen: Mutex::new(Vec::new()) })
        }
    }

    #[async_trait]
    impl GhRunner for ScriptedGh {
        async fn raw(&self, command: &GhCommand, _cwd: &Path, _cancel: &CancellationToken) -> Result<GhOutput, ScmFailure> {
            self.seen.lock().unwrap().push(command.clone());
            Ok(self.replies.lock().unwrap().pop_front().unwrap_or(GhOutput { code: Some(1), stdout: String::new(), stderr: "unexpected call".into() }))
        }
    }

    fn remote() -> RemoteRepoRef {
        RemoteRepoRef { host: "github.com".into(), owner: "AquilaXk".into(), repo: "easyhub".into() }
    }

    fn ok_json(v: Value) -> GhOutput {
        GhOutput { code: Some(0), stdout: v.to_string(), stderr: String::new() }
    }

    fn sample_node(num: u64, state: &str) -> Value {
        json!({
            "number": num,
            "title": format!("PR #{num}"),
            "isDraft": false,
            "state": state,
            "url": format!("https://github.com/AquilaXk/easyhub/pull/{num}"),
            "updatedAt": "2026-12-07T00:00:00Z",
            "headRefName": format!("feat/{num}"),
            "headRefOid": "0123456789abcdef0123456789abcdef01234567",
            "baseRefName": "main",
            "reviewDecision": "APPROVED",
            "author": { "login": "alice" },
            "commits": { "nodes": [{ "commit": { "statusCheckRollup": { "contexts": { "nodes": [
                { "__typename": "CheckRun", "conclusion": "SUCCESS", "status": "COMPLETED" },
                { "__typename": "StatusContext", "state": "PENDING" }
            ] } } } }] }
        })
    }

    fn test_adapter(runner: Arc<dyn GhRunner>) -> GitHubForgeAdapter {
        let tokens = easyhub_rt::testing::tokens();
        GitHubForgeAdapter::new(Arc::new(GhClient::new(runner, RepoLocks::new(), tokens.maintenance_io)))
    }

    #[tokio::test]
    async fn graphql_pagination_collects_pages_and_detects_cursor_cycles() {
        let runner = ScriptedGh::new(vec![
            ok_json(json!({ "data": { "repository": { "pullRequests": {
                "pageInfo": { "hasNextPage": true, "endCursor": "c1" },
                "nodes": [sample_node(1, "OPEN")]
            } } } })),
            ok_json(json!({ "data": { "repository": { "pullRequests": {
                "pageInfo": { "hasNextPage": false, "endCursor": "c2" },
                "nodes": [sample_node(2, "OPEN")]
            } } } })),
        ]);
        let adapter = test_adapter(runner.clone());
        let prs = adapter.poll_open_prs_graphql(&remote(), Path::new("/tmp"), &CancellationToken::new(), 10, 5, 50).await.unwrap();
        assert_eq!(prs.len(), 2);
        assert_eq!(prs[0].number, 1);
        assert_eq!(prs[0].checks, CheckSummary { total: 2, passing: 1, failing: 0, pending: 1 });
        assert_eq!(prs[1].number, 2);

        // Cursor cycle fails closed immediately.
        let cyclic = ScriptedGh::new(vec![
            ok_json(json!({ "data": { "repository": { "pullRequests": {
                "pageInfo": { "hasNextPage": true, "endCursor": "loop-cursor" },
                "nodes": [sample_node(1, "OPEN")]
            } } } })),
            ok_json(json!({ "data": { "repository": { "pullRequests": {
                "pageInfo": { "hasNextPage": true, "endCursor": "loop-cursor" },
                "nodes": [sample_node(2, "OPEN")]
            } } } })),
        ]);
        let adapter = test_adapter(cyclic);
        let err = adapter.poll_open_prs_graphql(&remote(), Path::new("/tmp"), &CancellationToken::new(), 10, 5, 50).await.unwrap_err();
        assert!(err.to_string().contains("cursor cycle"), "{err}");
    }

    #[tokio::test]
    async fn graphql_batch_polls_multiple_pr_numbers_and_rejects_bad_urls_or_errors() {
        let runner = ScriptedGh::new(vec![ok_json(json!({
            "data": { "repository": {
                "pr_0": sample_node(10, "OPEN"),
                "pr_1": sample_node(11, "MERGED")
            } }
        }))]);
        let adapter = test_adapter(runner.clone());
        let prs = adapter.poll_pr_batch_graphql(&remote(), Path::new("/tmp"), &CancellationToken::new(), &[10, 11, 10]).await.unwrap();
        assert_eq!(prs.len(), 2);
        assert_eq!(prs[0].state, ChangeRequestState::Open { draft: false });
        assert_eq!(prs[1].state, ChangeRequestState::Merged);
        assert_eq!(runner.seen.lock().unwrap().len(), 1);

        // Rejects non-HTTP(S) URL fail-closed.
        let mut bad_node = sample_node(12, "OPEN");
        bad_node["url"] = json!("javascript:alert(1)");
        let evil = ScriptedGh::new(vec![ok_json(json!({ "data": { "repository": { "pr_0": bad_node } } }))]);
        let adapter = test_adapter(evil);
        assert!(adapter.poll_pr_batch_graphql(&remote(), Path::new("/tmp"), &CancellationToken::new(), &[12]).await.is_err());

        // Rejects GraphQL errors array fail-closed.
        let gql_err = ScriptedGh::new(vec![ok_json(json!({ "errors": [{ "message": "API rate limit exceeded" }] }))]);
        let adapter = test_adapter(gql_err);
        assert!(adapter.poll_pr_batch_graphql(&remote(), Path::new("/tmp"), &CancellationToken::new(), &[12]).await.is_err());

        // Rejects control characters in GraphQL endCursor and invalid RemoteRepoRef fail-closed.
        let bad_cursor = ScriptedGh::new(vec![ok_json(json!({ "data": { "repository": { "pullRequests": {
            "pageInfo": { "hasNextPage": true, "endCursor": "cur\nsor" },
            "nodes": [sample_node(1, "OPEN")]
        } } } }))]);
        let adapter = test_adapter(bad_cursor);
        assert!(adapter.poll_open_prs_graphql(&remote(), Path::new("/tmp"), &CancellationToken::new(), 10, 5, 50).await.is_err());

        let bad_remote = RemoteRepoRef { host: "github.com".into(), owner: "--flag".into(), repo: "repo".into() };
        assert!(adapter.poll_open_prs_graphql(&bad_remote, Path::new("/tmp"), &CancellationToken::new(), 10, 5, 50).await.is_err());
    }
}
