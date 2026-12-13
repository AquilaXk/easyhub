// Generated from the Rust crates easyhub-protocol and easyhub-app-protocol
// (cargo test -p easyhub-app-protocol with EASYHUB_UPDATE_PROTOCOL_GOLDEN=1). Do not edit.

import type { JsonValue, LocalGitUnavailableCode, LoginFlowId, OpId } from "./common.ts";

/**
 * Params of `git/abortOperation`.
 */
export type GitAbortOperationParams = { opId: OpId, cwd: string, };

/**
 * Params of `git/amend`.
 */
export type GitAmendParams = { opId: OpId, cwd: string, message?: string, };

/**
 * Params of `git/applyPatch`.
 */
export type GitApplyPatchParams = { opId: OpId, cwd: string, path: string, patch: string, reverse?: boolean, };

/**
 * Params of `git/branches`.
 */
export type GitBranchesParams = { cwd: string, };

/**
 * Params of `git/cherryPickCommit`.
 */
export type GitCherryPickCommitParams = { opId: OpId, cwd: string, value: string, };

/**
 * Params of `git/cli/install`.
 */
export type GitCliInstallParams = { opId: OpId, };

/**
 * Params of `git/cliStatus`.
 */
export type GitCliStatusParams = { refresh?: boolean, };

/**
 * Params of `git/commit`.
 */
export type GitCommitParams = { opId: OpId, cwd: string, message: string, };

/**
 * Input of `git/commitPaths` (`gitCommitPaths(cwd, message, paths)`).
 */
export type GitCommitPathsInput = {
/**
 * 1–20 000 characters.
 */
message: string,
/**
 * Repository-relative, 1–500 paths.
 */
paths: Array<string>, };

/**
 * Params of `git/commitPaths`.
 */
export type GitCommitPathsParams = { opId: OpId, cwd: string, input: GitCommitPathsInput, };

/**
 * Params of `git/continue`.
 */
export type GitContinueParams = { opId: OpId, cwd: string, };

/**
 * Params of `git/createTag`.
 */
export type GitCreateTagParams = { opId: OpId, cwd: string, value: string, at: string, };

/**
 * Input of `git/deleteBranch` (`gitDeleteBranch(cwd, branch)`): a local branch.
 */
export type GitDeleteBranchInput = { branch: string, };

/**
 * Params of `git/deleteBranch`.
 */
export type GitDeleteBranchParams = { opId: OpId, cwd: string, input: GitDeleteBranchInput, };

/**
 * Params of `git/deleteTag`.
 */
export type GitDeleteTagParams = { opId: OpId, cwd: string, value: string, };

/**
 * Params of `git/diff`.
 */
export type GitDiffParams = { cwd: string, path: string, staged: boolean, worktreeOnly?: boolean, untracked?: boolean, };

/**
 * Params of `git/fetch`.
 */
export type GitFetchParams = { opId: OpId, cwd: string, };

/**
 * Params of `git/globalConfig/read`.
 */
export type GitGlobalConfigReadParams = Record<string, never>;

/**
 * Params of `git/globalConfig/write`.
 */
export type GitGlobalConfigWriteParams = { opId: OpId, key: string, value: string, };

/**
 * Params of `git/ignore`.
 */
export type GitIgnoreParams = { opId: OpId, cwd: string, path: string, scope?: string, };

/**
 * Params of `git/log`.
 */
export type GitLogParams = { cwd: string, query?: string, skip?: number, limit?: number, };

/**
 * The `git` built-in module: install/enable preference plus local `git` CLI availability.
 */
export type GitModule = { enabled: boolean, installed: boolean, localGitAvailable: boolean, localGitUnavailableCode?: LocalGitUnavailableCode, localGitUnavailableReason?: string, };

/**
 * Params of `git/pull`.
 */
export type GitPullParams = { opId: OpId, cwd: string, };

/**
 * Params of `git/push`.
 */
export type GitPushParams = { opId: OpId, cwd: string, };

/**
 * Input of `git/renameBranch` (`gitRenameBranch(cwd, branch, nextBranch)`).
 */
export type GitRenameBranchInput = { branch: string, nextBranch: string, };

/**
 * Params of `git/renameBranch`.
 */
export type GitRenameBranchParams = { opId: OpId, cwd: string, input: GitRenameBranchInput, };

/**
 * Input of `git/requestContext` (`requiredGitRequestContextInput`): the listed
 * repository-relative files (0–500, may be empty) and an optional base branch.
 */
export type GitRequestContextInput = { paths: Array<string>,
/**
 * Absent or empty: no base branch.
 */
base?: string, };

/**
 * Params of `git/requestContext`.
 */
export type GitRequestContextParams = { cwd: string, input: GitRequestContextInput, };

/**
 * Params of `git/resetToCommit`.
 */
export type GitResetToCommitParams = { opId: OpId, cwd: string, value: string, mode: string, confirmedDirty?: boolean, };

/**
 * Params of `git/revertCommit`.
 */
export type GitRevertCommitParams = { opId: OpId, cwd: string, value: string, };

/**
 * Params of `git/revertFile`.
 */
export type GitRevertFileParams = { opId: OpId, cwd: string, path: string, untracked: boolean, mode?: string, };

/**
 * Params of `git/showDiff`.
 */
export type GitShowDiffParams = { cwd: string, hash: string, path: string, };

/**
 * Params of `git/showFile`.
 */
export type GitShowFileParams = { cwd: string, rev: string, path: string, };

/**
 * Params of `git/show`.
 */
export type GitShowParams = { cwd: string, hash: string, };

/**
 * Params of `git/stage`.
 */
export type GitStageParams = { opId: OpId, cwd: string, paths: Array<string>, };

/**
 * Params of `git/stashApply`.
 */
export type GitStashApplyParams = { opId: OpId, cwd: string, ref: string, };

/**
 * Params of `git/stashDrop`.
 */
export type GitStashDropParams = { opId: OpId, cwd: string, ref: string, };

/**
 * Params of `git/stashList`.
 */
export type GitStashListParams = { cwd: string, };

/**
 * Params of `git/stash`.
 */
export type GitStashParams = { opId: OpId, cwd: string, message?: string, };

/**
 * Params of `git/stashPop`.
 */
export type GitStashPopParams = { opId: OpId, cwd: string, };

/**
 * Params of `git/status`.
 */
export type GitStatusParams = { cwd: string, reuseLineStats?: boolean, skipLineStats?: boolean, };

/**
 * Params of `git/sync`.
 */
export type GitSyncParams = { opId: OpId, cwd: string, };

/**
 * Params of `git/undoLastCommit`.
 */
export type GitUndoLastCommitParams = { opId: OpId, cwd: string, };

/**
 * Params of `git/unstage`.
 */
export type GitUnstageParams = { opId: OpId, cwd: string, paths: Array<string>, };

/**
 * Params of `git/unwatch`.
 */
export type GitUnwatchParams = { cwd: string, };

/**
 * Params of `git/watch`.
 */
export type GitWatchParams = { cwd: string, };

/**
 * Params of `github/account`.
 */
export type GithubAccountParams = Record<string, never>;

/**
 * Params of `github/install`.
 */
export type GithubInstallParams = { opId: OpId, };

/**
 * Params of `github/login/cancel`.
 */
export type GithubLoginCancelParams = { opId: OpId, flowId: LoginFlowId, };

/**
 * Params of `github/login/openBrowser`.
 */
export type GithubLoginOpenBrowserParams = { opId: OpId, flowId: LoginFlowId, };

/**
 * Params of `github/login/start`.
 */
export type GithubLoginStartParams = { opId: OpId, openBrowser?: boolean, };

/**
 * Params of `github/login/status`.
 */
export type GithubLoginStatusParams = { flowId: LoginFlowId, };

/**
 * Params of `github/logout`.
 */
export type GithubLogoutParams = { opId: OpId, };

/**
 * Params of `github/pr/checkout`.
 */
export type GithubPrCheckoutParams = { opId: OpId, cwd: string, value: JsonValue, };

/**
 * Params of `github/pr/create`.
 */
export type GithubPrCreateParams = { opId: OpId, cwd: string, value: JsonValue, };

/**
 * Params of `github/pr/defaultBranch`.
 */
export type GithubPrDefaultBranchParams = { cwd: string, };

/**
 * Params of `github/pr/diff`.
 */
export type GithubPrDiffParams = { cwd: string, value: JsonValue, };

/**
 * Params of `github/pr/list`.
 */
export type GithubPrListParams = { cwd: string, };

/**
 * Params of `github/pr/merge`.
 */
export type GithubPrMergeParams = { opId: OpId, cwd: string, value: JsonValue, method: JsonValue, };

/**
 * Params of `github/pr/view`.
 */
export type GithubPrViewParams = { cwd: string, value: JsonValue, };

/**
 * Params of `github/request`.
 */
export type GithubRequestParams = { opId: OpId, cwd: string, input: JsonValue, };

/**
 * Params of `github/star`.
 */
export type GithubStarParams = { opId: OpId, };

/**
 * Params of `github/starStatus`.
 */
export type GithubStarStatusParams = Record<string, never>;

/**
 * Params of `github/status`.
 */
export type GithubStatusParams = { refresh?: boolean, };
