//! Git, GitHub, review, process, terminal, and system client methods.

macro_rules! rows {
    ($cb:ident ! (@acc { $($acc:tt)* } $rest:tt)) => {
        $cb!(@acc {
            $($acc)*
            /// Repository status.
            GitStatus => "git/status" {
                params: GitStatusParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Branches.
            GitBranches => "git/branches" {
                params: GitBranchesParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// History.
            GitLog => "git/log" {
                params: GitLogParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// One commit.
            GitShow => "git/show" {
                params: GitShowParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// One commit file diff.
            GitShowDiff => "git/showDiff" {
                params: GitShowDiffParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// File at a revision.
            GitShowFile => "git/showFile" {
                params: GitShowFileParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Working diff.
            GitDiff => "git/diff" {
                params: GitDiffParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Stashes.
            GitStashList => "git/stashList" {
                params: GitStashListParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Context for a git request.
            GitRequestContext => "git/requestContext" {
                params: GitRequestContextParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// git CLI presence.
            GitCliStatus => "git/cliStatus" {
                params: GitCliStatusParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Global git identity config.
            GitGlobalConfigRead => "git/globalConfig/read" {
                params: GitGlobalConfigReadParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Subscribe `git:<root>` (section `gitStatus`).
            GitWatch => "git/watch" {
                params: GitWatchParams,
                result: v2::feed::Subscription,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh],
            },
            /// Unsubscribe `git:<root>`.
            GitUnwatch => "git/unwatch" {
                params: GitUnwatchParams,
                result: v2::feed::EmptyResult,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh],
            },
            /// Stage.
            GitStage => "git/stage" {
                params: GitStageParams,
                result: JsonValue,
                scope: repo(cwd),
                class: C2,
                mutation: op(Git),
                origins: [Local, Ssh, Relay],
            },
            /// Unstage.
            GitUnstage => "git/unstage" {
                params: GitUnstageParams,
                result: JsonValue,
                scope: repo(cwd),
                class: C2,
                mutation: op(Git),
                origins: [Local, Ssh, Relay],
            },
            /// Commit.
            GitCommit => "git/commit" {
                params: GitCommitParams,
                result: JsonValue,
                scope: repo(cwd),
                class: C2,
                mutation: op(Git),
                origins: [Local, Ssh, Relay],
            },
            /// Commit selected paths (commit transaction).
            GitCommitPaths => "git/commitPaths" {
                params: GitCommitPathsParams,
                result: JsonValue,
                scope: repo(cwd),
                class: C2,
                mutation: op(Git),
                origins: [Local, Ssh, Relay],
            },
            /// Amend.
            GitAmend => "git/amend" {
                params: GitAmendParams,
                result: JsonValue,
                scope: repo(cwd),
                class: C2,
                mutation: op(Git),
                origins: [Local, Ssh, Relay],
            },
            /// Undo last commit.
            GitUndoLastCommit => "git/undoLastCommit" {
                params: GitUndoLastCommitParams,
                result: JsonValue,
                scope: repo(cwd),
                class: C2,
                mutation: op(Git),
                origins: [Local, Ssh, Relay],
            },
            /// Push (external effect).
            GitPush => "git/push" {
                params: GitPushParams,
                result: JsonValue,
                scope: repo(cwd),
                class: C2,
                mutation: op(Git),
                origins: [Local, Ssh, Relay],
            },
            /// Pull (external effect).
            GitPull => "git/pull" {
                params: GitPullParams,
                result: JsonValue,
                scope: repo(cwd),
                class: C2,
                mutation: op(Git),
                origins: [Local, Ssh, Relay],
            },
            /// Fetch (external effect).
            GitFetch => "git/fetch" {
                params: GitFetchParams,
                result: JsonValue,
                scope: repo(cwd),
                class: C2,
                mutation: op(Git),
                origins: [Local, Ssh, Relay],
            },
            /// Pull then push (external effect).
            GitSync => "git/sync" {
                params: GitSyncParams,
                result: JsonValue,
                scope: repo(cwd),
                class: C2,
                mutation: op(Git),
                origins: [Local, Ssh, Relay],
            },
            /// Stash.
            GitStash => "git/stash" {
                params: GitStashParams,
                result: JsonValue,
                scope: repo(cwd),
                class: C2,
                mutation: op(Git),
                origins: [Local, Ssh, Relay],
            },
            /// Stash pop.
            GitStashPop => "git/stashPop" {
                params: GitStashPopParams,
                result: JsonValue,
                scope: repo(cwd),
                class: C2,
                mutation: op(Git),
                origins: [Local, Ssh, Relay],
            },
            /// Stash apply.
            GitStashApply => "git/stashApply" {
                params: GitStashApplyParams,
                result: JsonValue,
                scope: repo(cwd),
                class: C2,
                mutation: op(Git),
                origins: [Local, Ssh, Relay],
            },
            /// Stash drop.
            GitStashDrop => "git/stashDrop" {
                params: GitStashDropParams,
                result: JsonValue,
                scope: repo(cwd),
                class: C2,
                mutation: op(Git),
                origins: [Local, Ssh, Relay],
            },
            /// Create tag.
            GitCreateTag => "git/createTag" {
                params: GitCreateTagParams,
                result: JsonValue,
                scope: repo(cwd),
                class: C2,
                mutation: op(Git),
                origins: [Local, Ssh, Relay],
            },
            /// Delete tag.
            GitDeleteTag => "git/deleteTag" {
                params: GitDeleteTagParams,
                result: JsonValue,
                scope: repo(cwd),
                class: C2,
                mutation: op(Git),
                origins: [Local, Ssh, Relay],
            },
            /// Delete branch.
            GitDeleteBranch => "git/deleteBranch" {
                params: GitDeleteBranchParams,
                result: JsonValue,
                scope: repo(cwd),
                class: C2,
                mutation: op(Git),
                origins: [Local, Ssh, Relay],
            },
            /// Rename branch.
            GitRenameBranch => "git/renameBranch" {
                params: GitRenameBranchParams,
                result: JsonValue,
                scope: repo(cwd),
                class: C2,
                mutation: op(Git),
                origins: [Local, Ssh, Relay],
            },
            /// Reset.
            GitResetToCommit => "git/resetToCommit" {
                params: GitResetToCommitParams,
                result: JsonValue,
                scope: repo(cwd),
                class: C2,
                mutation: op(Git),
                origins: [Local, Ssh, Relay],
            },
            /// Revert a commit.
            GitRevertCommit => "git/revertCommit" {
                params: GitRevertCommitParams,
                result: JsonValue,
                scope: repo(cwd),
                class: C2,
                mutation: op(Git),
                origins: [Local, Ssh, Relay],
            },
            /// Revert a file.
            GitRevertFile => "git/revertFile" {
                params: GitRevertFileParams,
                result: JsonValue,
                scope: repo(cwd),
                class: C2,
                mutation: op(Git),
                origins: [Local, Ssh, Relay],
            },
            /// Cherry-pick.
            GitCherryPickCommit => "git/cherryPickCommit" {
                params: GitCherryPickCommitParams,
                result: JsonValue,
                scope: repo(cwd),
                class: C2,
                mutation: op(Git),
                origins: [Local, Ssh, Relay],
            },
            /// Apply a patch.
            GitApplyPatch => "git/applyPatch" {
                params: GitApplyPatchParams,
                result: JsonValue,
                scope: repo(cwd),
                class: C2,
                mutation: op(Git),
                origins: [Local, Ssh, Relay],
            },
            /// Add to an ignore file.
            GitIgnore => "git/ignore" {
                params: GitIgnoreParams,
                result: JsonValue,
                scope: repo(cwd),
                class: C2,
                mutation: op(Git),
                origins: [Local, Ssh, Relay],
            },
            /// Continue an operation.
            GitContinue => "git/continue" {
                params: GitContinueParams,
                result: JsonValue,
                scope: repo(cwd),
                class: C2,
                mutation: op(Git),
                origins: [Local, Ssh, Relay],
            },
            /// Abort an operation.
            GitAbortOperation => "git/abortOperation" {
                params: GitAbortOperationParams,
                result: JsonValue,
                scope: repo(cwd),
                class: C2,
                mutation: op(Git),
                origins: [Local, Ssh, Relay],
            },
            /// Write global git identity config.
            GitGlobalConfigWrite => "git/globalConfig/write" {
                params: GitGlobalConfigWriteParams,
                result: JsonValue,
                scope: none,
                class: C2,
                mutation: op(Git),
                origins: [Local, Ssh, Relay],
            },
            /// Install the git CLI (external effect).
            GitCliInstall => "git/cli/install" {
                params: GitCliInstallParams,
                result: JsonValue,
                scope: none,
                class: C2,
                mutation: op(Git),
                origins: [Local, Ssh, Relay],
            },
            /// GitHub CLI status.
            GithubStatus => "github/status" {
                params: GithubStatusParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Signed-in account.
            GithubAccount => "github/account" {
                params: GithubAccountParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Start `gh auth login`; progress on `login:<flowId>`.
            GithubLoginStart => "github/login/start" {
                params: GithubLoginStartParams,
                result: JsonValue,
                scope: none,
                class: C2,
                mutation: op(Github),
                origins: [Local, Ssh, Relay],
            },
            /// Login flow snapshot read.
            GithubLoginStatus => "github/login/status" {
                params: GithubLoginStatusParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Open the verification page.
            GithubLoginOpenBrowser => "github/login/openBrowser" {
                params: GithubLoginOpenBrowserParams,
                result: JsonValue,
                scope: keyed_text("githubLogin", flow_id, 200),
                class: C2,
                mutation: op(Github),
                origins: [Local, Ssh, Relay],
            },
            /// Cancel the flow.
            GithubLoginCancel => "github/login/cancel" {
                params: GithubLoginCancelParams,
                result: JsonValue,
                scope: keyed_text("githubLogin", flow_id, 200),
                class: C2,
                mutation: op(Github),
                origins: [Local, Ssh, Relay],
            },
            /// Sign out.
            GithubLogout => "github/logout" {
                params: GithubLogoutParams,
                result: JsonValue,
                scope: none,
                class: C2,
                mutation: op(Github),
                origins: [Local, Ssh, Relay],
            },
            /// Install the GitHub CLI.
            GithubInstall => "github/install" {
                params: GithubInstallParams,
                result: JsonValue,
                scope: none,
                class: C2,
                mutation: op(Github),
                origins: [Local, Ssh, Relay],
            },
            /// GitHub API request (never retried).
            GithubRequest => "github/request" {
                params: GithubRequestParams,
                result: JsonValue,
                scope: none,
                class: C2,
                mutation: op(Github),
                origins: [Local, Ssh, Relay],
            },
            /// Star status.
            GithubStarStatus => "github/starStatus" {
                params: GithubStarStatusParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Star the repository.
            GithubStar => "github/star" {
                params: GithubStarParams,
                result: JsonValue,
                scope: none,
                class: C2,
                mutation: op(Github),
                origins: [Local, Ssh, Relay],
            },
            /// Pull requests.
            GithubPrList => "github/pr/list" {
                params: GithubPrListParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// One pull request.
            GithubPrView => "github/pr/view" {
                params: GithubPrViewParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Pull request diff.
            GithubPrDiff => "github/pr/diff" {
                params: GithubPrDiffParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Default branch.
            GithubPrDefaultBranch => "github/pr/defaultBranch" {
                params: GithubPrDefaultBranchParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Create a pull request.
            GithubPrCreate => "github/pr/create" {
                params: GithubPrCreateParams,
                result: JsonValue,
                scope: none,
                class: C2,
                mutation: op(Github),
                origins: [Local, Ssh, Relay],
            },
            /// Check out a pull request.
            GithubPrCheckout => "github/pr/checkout" {
                params: GithubPrCheckoutParams,
                result: JsonValue,
                scope: repo(cwd),
                class: C2,
                mutation: op(Github),
                origins: [Local, Ssh, Relay],
            },
            /// Merge a pull request.
            GithubPrMerge => "github/pr/merge" {
                params: GithubPrMergeParams,
                result: JsonValue,
                scope: none,
                class: C2,
                mutation: op(Github),
                origins: [Local, Ssh, Relay],
            },
            /// Every review read (turn, session, repo); `pending{key}` while computing.
            ReviewDiffGet => "review/diff/get" {
                params: v2::domain::ReviewDiffGetParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Spawn; output on `process:<handle>`.
            ProcessSpawn => "process/spawn" {
                params: v2::domain::ProcessSpawnParams,
                result: v2::feed::Subscription,
                scope: process(process_handle),
                class: C2,
                mutation: op(Process),
                origins: [Local, Ssh],
            },
            /// Kill the process tree.
            ProcessKill => "process/kill" {
                params: ProcessKillParams,
                result: v2::feed::EmptyResult,
                scope: process(process_handle),
                class: C2,
                mutation: none,
                origins: [Local, Ssh],
            },
            /// Resize a PTY.
            ProcessResizePty => "process/resizePty" {
                params: ProcessResizePtyParams,
                result: v2::feed::EmptyResult,
                scope: process(process_handle),
                class: C2,
                mutation: none,
                origins: [Local, Ssh],
            },
            /// Programmatic stdin with a result.
            ProcessWriteStdin => "process/writeStdin" {
                params: ProcessWriteStdinParams,
                result: v2::feed::EmptyResult,
                scope: process(process_handle),
                class: C2,
                mutation: none,
                origins: [Local, Ssh],
            },
            /// Create or reuse a terminal tab.
            TerminalEnsure => "terminal/ensure" {
                params: TerminalEnsureParams,
                result: JsonValue,
                scope: terminal_or_none(tab_id),
                class: C2,
                mutation: op(Terminal),
                origins: [Local, Ssh, Relay],
            },
            /// Subscribe `process:<tabId>`; snapshot = screen text.
            TerminalAttach => "terminal/attach" {
                params: TerminalAttachParams,
                result: JsonValue,
                scope: terminal(tab_id),
                class: C2,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Terminal profiles.
            TerminalProfiles => "terminal/profiles" {
                params: TerminalProfilesParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// This connection becomes the size owner.
            TerminalFocus => "terminal/focus" {
                params: TerminalFocusParams,
                result: v2::feed::EmptyResult,
                scope: terminal(tab_id),
                class: C2,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// xterm flow control.
            TerminalPause => "terminal/pause" {
                params: TerminalPauseParams,
                result: v2::feed::EmptyResult,
                scope: terminal(tab_id),
                class: C2,
                mutation: none,
                origins: [Local, Ssh],
            },
            /// xterm flow control.
            TerminalResume => "terminal/resume" {
                params: TerminalResumeParams,
                result: v2::feed::EmptyResult,
                scope: terminal(tab_id),
                class: C2,
                mutation: none,
                origins: [Local, Ssh],
            },
            /// Close a tab.
            TerminalDispose => "terminal/dispose" {
                params: TerminalDisposeParams,
                result: v2::feed::EmptyResult,
                scope: terminal(tab_id),
                class: C2,
                mutation: op(Terminal),
                origins: [Local, Ssh, Relay],
            },
            /// Subscribe `ports`; the sampler runs only while subscribed.
            SystemPortsSubscribe => "system/ports/subscribe" {
                params: SystemPortsSubscribeParams,
                result: v2::feed::Subscription,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh],
            },
            /// Unsubscribe `ports`.
            SystemPortsUnsubscribe => "system/ports/unsubscribe" {
                params: SystemPortsUnsubscribeParams,
                result: v2::feed::EmptyResult,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh],
            },
        } $rest);
    };
}

pub(super) use rows;
