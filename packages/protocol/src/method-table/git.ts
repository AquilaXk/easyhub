// Generated from the Rust crates easyhub-protocol and easyhub-app-protocol
// (cargo test -p easyhub-app-protocol with EASYHUB_UPDATE_PROTOCOL_GOLDEN=1). Do not edit.

export const gitClientMethods = [
  {
    "class": "C1",
    "method": "git/status",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "GitStatusParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "git/branches",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "GitBranchesParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "git/log",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "GitLogParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "git/show",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "GitShowParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "git/showDiff",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "GitShowDiffParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "git/showFile",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "GitShowFileParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "git/diff",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "GitDiffParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "git/stashList",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "GitStashListParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "git/requestContext",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "GitRequestContextParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "git/cliStatus",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "GitCliStatusParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "git/globalConfig/read",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "GitGlobalConfigReadParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "git/watch",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local",
      "ssh"
    ],
    "params": "GitWatchParams",
    "result": "v2::feed::Subscription",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "git/unwatch",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local",
      "ssh"
    ],
    "params": "GitUnwatchParams",
    "result": "v2::feed::EmptyResult",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "git/stage",
    "mutation": {
      "domain": "git",
      "kind": "op"
    },
    "opScope": {
      "domain": "git",
      "kind": "domain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "GitStageParams",
    "result": "JsonValue",
    "scope": {
      "field": "cwd",
      "kind": "repo"
    }
  },
  {
    "class": "C2",
    "method": "git/unstage",
    "mutation": {
      "domain": "git",
      "kind": "op"
    },
    "opScope": {
      "domain": "git",
      "kind": "domain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "GitUnstageParams",
    "result": "JsonValue",
    "scope": {
      "field": "cwd",
      "kind": "repo"
    }
  },
  {
    "class": "C2",
    "method": "git/commit",
    "mutation": {
      "domain": "git",
      "kind": "op"
    },
    "opScope": {
      "domain": "git",
      "kind": "domain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "GitCommitParams",
    "result": "JsonValue",
    "scope": {
      "field": "cwd",
      "kind": "repo"
    }
  },
  {
    "class": "C2",
    "method": "git/commitPaths",
    "mutation": {
      "domain": "git",
      "kind": "op"
    },
    "opScope": {
      "domain": "git",
      "kind": "domain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "GitCommitPathsParams",
    "result": "JsonValue",
    "scope": {
      "field": "cwd",
      "kind": "repo"
    }
  },
  {
    "class": "C2",
    "method": "git/amend",
    "mutation": {
      "domain": "git",
      "kind": "op"
    },
    "opScope": {
      "domain": "git",
      "kind": "domain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "GitAmendParams",
    "result": "JsonValue",
    "scope": {
      "field": "cwd",
      "kind": "repo"
    }
  },
  {
    "class": "C2",
    "method": "git/undoLastCommit",
    "mutation": {
      "domain": "git",
      "kind": "op"
    },
    "opScope": {
      "domain": "git",
      "kind": "domain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "GitUndoLastCommitParams",
    "result": "JsonValue",
    "scope": {
      "field": "cwd",
      "kind": "repo"
    }
  },
  {
    "class": "C2",
    "method": "git/push",
    "mutation": {
      "domain": "git",
      "kind": "op"
    },
    "opScope": {
      "domain": "git",
      "kind": "domain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "GitPushParams",
    "result": "JsonValue",
    "scope": {
      "field": "cwd",
      "kind": "repo"
    }
  },
  {
    "class": "C2",
    "method": "git/pull",
    "mutation": {
      "domain": "git",
      "kind": "op"
    },
    "opScope": {
      "domain": "git",
      "kind": "domain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "GitPullParams",
    "result": "JsonValue",
    "scope": {
      "field": "cwd",
      "kind": "repo"
    }
  },
  {
    "class": "C2",
    "method": "git/fetch",
    "mutation": {
      "domain": "git",
      "kind": "op"
    },
    "opScope": {
      "domain": "git",
      "kind": "domain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "GitFetchParams",
    "result": "JsonValue",
    "scope": {
      "field": "cwd",
      "kind": "repo"
    }
  },
  {
    "class": "C2",
    "method": "git/sync",
    "mutation": {
      "domain": "git",
      "kind": "op"
    },
    "opScope": {
      "domain": "git",
      "kind": "domain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "GitSyncParams",
    "result": "JsonValue",
    "scope": {
      "field": "cwd",
      "kind": "repo"
    }
  },
  {
    "class": "C2",
    "method": "git/stash",
    "mutation": {
      "domain": "git",
      "kind": "op"
    },
    "opScope": {
      "domain": "git",
      "kind": "domain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "GitStashParams",
    "result": "JsonValue",
    "scope": {
      "field": "cwd",
      "kind": "repo"
    }
  },
  {
    "class": "C2",
    "method": "git/stashPop",
    "mutation": {
      "domain": "git",
      "kind": "op"
    },
    "opScope": {
      "domain": "git",
      "kind": "domain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "GitStashPopParams",
    "result": "JsonValue",
    "scope": {
      "field": "cwd",
      "kind": "repo"
    }
  },
  {
    "class": "C2",
    "method": "git/stashApply",
    "mutation": {
      "domain": "git",
      "kind": "op"
    },
    "opScope": {
      "domain": "git",
      "kind": "domain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "GitStashApplyParams",
    "result": "JsonValue",
    "scope": {
      "field": "cwd",
      "kind": "repo"
    }
  },
  {
    "class": "C2",
    "method": "git/stashDrop",
    "mutation": {
      "domain": "git",
      "kind": "op"
    },
    "opScope": {
      "domain": "git",
      "kind": "domain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "GitStashDropParams",
    "result": "JsonValue",
    "scope": {
      "field": "cwd",
      "kind": "repo"
    }
  },
  {
    "class": "C2",
    "method": "git/createTag",
    "mutation": {
      "domain": "git",
      "kind": "op"
    },
    "opScope": {
      "domain": "git",
      "kind": "domain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "GitCreateTagParams",
    "result": "JsonValue",
    "scope": {
      "field": "cwd",
      "kind": "repo"
    }
  },
  {
    "class": "C2",
    "method": "git/deleteTag",
    "mutation": {
      "domain": "git",
      "kind": "op"
    },
    "opScope": {
      "domain": "git",
      "kind": "domain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "GitDeleteTagParams",
    "result": "JsonValue",
    "scope": {
      "field": "cwd",
      "kind": "repo"
    }
  },
  {
    "class": "C2",
    "method": "git/deleteBranch",
    "mutation": {
      "domain": "git",
      "kind": "op"
    },
    "opScope": {
      "domain": "git",
      "kind": "domain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "GitDeleteBranchParams",
    "result": "JsonValue",
    "scope": {
      "field": "cwd",
      "kind": "repo"
    }
  },
  {
    "class": "C2",
    "method": "git/renameBranch",
    "mutation": {
      "domain": "git",
      "kind": "op"
    },
    "opScope": {
      "domain": "git",
      "kind": "domain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "GitRenameBranchParams",
    "result": "JsonValue",
    "scope": {
      "field": "cwd",
      "kind": "repo"
    }
  },
  {
    "class": "C2",
    "method": "git/resetToCommit",
    "mutation": {
      "domain": "git",
      "kind": "op"
    },
    "opScope": {
      "domain": "git",
      "kind": "domain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "GitResetToCommitParams",
    "result": "JsonValue",
    "scope": {
      "field": "cwd",
      "kind": "repo"
    }
  },
  {
    "class": "C2",
    "method": "git/revertCommit",
    "mutation": {
      "domain": "git",
      "kind": "op"
    },
    "opScope": {
      "domain": "git",
      "kind": "domain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "GitRevertCommitParams",
    "result": "JsonValue",
    "scope": {
      "field": "cwd",
      "kind": "repo"
    }
  },
  {
    "class": "C2",
    "method": "git/revertFile",
    "mutation": {
      "domain": "git",
      "kind": "op"
    },
    "opScope": {
      "domain": "git",
      "kind": "domain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "GitRevertFileParams",
    "result": "JsonValue",
    "scope": {
      "field": "cwd",
      "kind": "repo"
    }
  },
  {
    "class": "C2",
    "method": "git/cherryPickCommit",
    "mutation": {
      "domain": "git",
      "kind": "op"
    },
    "opScope": {
      "domain": "git",
      "kind": "domain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "GitCherryPickCommitParams",
    "result": "JsonValue",
    "scope": {
      "field": "cwd",
      "kind": "repo"
    }
  },
  {
    "class": "C2",
    "method": "git/applyPatch",
    "mutation": {
      "domain": "git",
      "kind": "op"
    },
    "opScope": {
      "domain": "git",
      "kind": "domain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "GitApplyPatchParams",
    "result": "JsonValue",
    "scope": {
      "field": "cwd",
      "kind": "repo"
    }
  },
  {
    "class": "C2",
    "method": "git/ignore",
    "mutation": {
      "domain": "git",
      "kind": "op"
    },
    "opScope": {
      "domain": "git",
      "kind": "domain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "GitIgnoreParams",
    "result": "JsonValue",
    "scope": {
      "field": "cwd",
      "kind": "repo"
    }
  },
  {
    "class": "C2",
    "method": "git/continue",
    "mutation": {
      "domain": "git",
      "kind": "op"
    },
    "opScope": {
      "domain": "git",
      "kind": "domain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "GitContinueParams",
    "result": "JsonValue",
    "scope": {
      "field": "cwd",
      "kind": "repo"
    }
  },
  {
    "class": "C2",
    "method": "git/abortOperation",
    "mutation": {
      "domain": "git",
      "kind": "op"
    },
    "opScope": {
      "domain": "git",
      "kind": "domain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "GitAbortOperationParams",
    "result": "JsonValue",
    "scope": {
      "field": "cwd",
      "kind": "repo"
    }
  },
  {
    "class": "C2",
    "method": "git/globalConfig/write",
    "mutation": {
      "domain": "git",
      "kind": "op"
    },
    "opScope": {
      "domain": "git",
      "kind": "domain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "GitGlobalConfigWriteParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "git/cli/install",
    "mutation": {
      "domain": "git",
      "kind": "op"
    },
    "opScope": {
      "domain": "git",
      "kind": "domain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "GitCliInstallParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "github/status",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "GithubStatusParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "github/account",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "GithubAccountParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "github/login/start",
    "mutation": {
      "domain": "github",
      "kind": "op"
    },
    "opScope": {
      "domain": "github",
      "kind": "domain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "GithubLoginStartParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "github/login/status",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "GithubLoginStatusParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "github/login/openBrowser",
    "mutation": {
      "domain": "github",
      "kind": "op"
    },
    "opScope": {
      "domain": "github",
      "kind": "domain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "GithubLoginOpenBrowserParams",
    "result": "JsonValue",
    "scope": {
      "field": "flowId",
      "kind": "keyed",
      "namespace": "githubLogin"
    }
  },
  {
    "class": "C2",
    "method": "github/login/cancel",
    "mutation": {
      "domain": "github",
      "kind": "op"
    },
    "opScope": {
      "domain": "github",
      "kind": "domain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "GithubLoginCancelParams",
    "result": "JsonValue",
    "scope": {
      "field": "flowId",
      "kind": "keyed",
      "namespace": "githubLogin"
    }
  },
  {
    "class": "C2",
    "method": "github/logout",
    "mutation": {
      "domain": "github",
      "kind": "op"
    },
    "opScope": {
      "domain": "github",
      "kind": "domain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "GithubLogoutParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "github/install",
    "mutation": {
      "domain": "github",
      "kind": "op"
    },
    "opScope": {
      "domain": "github",
      "kind": "domain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "GithubInstallParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "github/request",
    "mutation": {
      "domain": "github",
      "kind": "op"
    },
    "opScope": {
      "domain": "github",
      "kind": "domain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "GithubRequestParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "github/starStatus",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "GithubStarStatusParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "github/star",
    "mutation": {
      "domain": "github",
      "kind": "op"
    },
    "opScope": {
      "domain": "github",
      "kind": "domain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "GithubStarParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "github/pr/list",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "GithubPrListParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "github/pr/view",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "GithubPrViewParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "github/pr/diff",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "GithubPrDiffParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "github/pr/defaultBranch",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "GithubPrDefaultBranchParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "github/pr/create",
    "mutation": {
      "domain": "github",
      "kind": "op"
    },
    "opScope": {
      "domain": "github",
      "kind": "domain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "GithubPrCreateParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "github/pr/checkout",
    "mutation": {
      "domain": "github",
      "kind": "op"
    },
    "opScope": {
      "domain": "github",
      "kind": "domain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "GithubPrCheckoutParams",
    "result": "JsonValue",
    "scope": {
      "field": "cwd",
      "kind": "repo"
    }
  },
  {
    "class": "C2",
    "method": "github/pr/merge",
    "mutation": {
      "domain": "github",
      "kind": "op"
    },
    "opScope": {
      "domain": "github",
      "kind": "domain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "GithubPrMergeParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "review/diff/get",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "v2::domain::ReviewDiffGetParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "process/spawn",
    "mutation": {
      "domain": "process",
      "kind": "op"
    },
    "opScope": {
      "domain": "process",
      "kind": "domain"
    },
    "origins": [
      "local",
      "ssh"
    ],
    "params": "v2::domain::ProcessSpawnParams",
    "result": "v2::feed::Subscription",
    "scope": {
      "field": "processHandle",
      "kind": "process"
    }
  },
  {
    "class": "C2",
    "method": "process/kill",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local",
      "ssh"
    ],
    "params": "ProcessKillParams",
    "result": "v2::feed::EmptyResult",
    "scope": {
      "field": "processHandle",
      "kind": "process"
    }
  },
  {
    "class": "C2",
    "method": "process/resizePty",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local",
      "ssh"
    ],
    "params": "ProcessResizePtyParams",
    "result": "v2::feed::EmptyResult",
    "scope": {
      "field": "processHandle",
      "kind": "process"
    }
  },
  {
    "class": "C2",
    "method": "process/writeStdin",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local",
      "ssh"
    ],
    "params": "ProcessWriteStdinParams",
    "result": "v2::feed::EmptyResult",
    "scope": {
      "field": "processHandle",
      "kind": "process"
    }
  },
  {
    "class": "C2",
    "method": "terminal/ensure",
    "mutation": {
      "domain": "terminal",
      "kind": "op"
    },
    "opScope": {
      "domain": "terminal",
      "kind": "domain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "TerminalEnsureParams",
    "result": "JsonValue",
    "scope": {
      "field": "tabId",
      "kind": "terminalOrNone"
    }
  },
  {
    "class": "C2",
    "method": "terminal/attach",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "TerminalAttachParams",
    "result": "JsonValue",
    "scope": {
      "field": "tabId",
      "kind": "terminal"
    }
  },
  {
    "class": "C1",
    "method": "terminal/profiles",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "TerminalProfilesParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "terminal/focus",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "TerminalFocusParams",
    "result": "v2::feed::EmptyResult",
    "scope": {
      "field": "tabId",
      "kind": "terminal"
    }
  },
  {
    "class": "C2",
    "method": "terminal/pause",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local",
      "ssh"
    ],
    "params": "TerminalPauseParams",
    "result": "v2::feed::EmptyResult",
    "scope": {
      "field": "tabId",
      "kind": "terminal"
    }
  },
  {
    "class": "C2",
    "method": "terminal/resume",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local",
      "ssh"
    ],
    "params": "TerminalResumeParams",
    "result": "v2::feed::EmptyResult",
    "scope": {
      "field": "tabId",
      "kind": "terminal"
    }
  },
  {
    "class": "C2",
    "method": "terminal/dispose",
    "mutation": {
      "domain": "terminal",
      "kind": "op"
    },
    "opScope": {
      "domain": "terminal",
      "kind": "domain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "TerminalDisposeParams",
    "result": "v2::feed::EmptyResult",
    "scope": {
      "field": "tabId",
      "kind": "terminal"
    }
  },
  {
    "class": "C1",
    "method": "system/ports/subscribe",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local",
      "ssh"
    ],
    "params": "SystemPortsSubscribeParams",
    "result": "v2::feed::Subscription",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "system/ports/unsubscribe",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local",
      "ssh"
    ],
    "params": "SystemPortsUnsubscribeParams",
    "result": "v2::feed::EmptyResult",
    "scope": {
      "kind": "none"
    }
  }
] as const;
