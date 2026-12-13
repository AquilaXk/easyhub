// Generated from the Rust crates easyhub-protocol and easyhub-app-protocol
// (cargo test -p easyhub-app-protocol with EASYHUB_UPDATE_PROTOCOL_GOLDEN=1). Do not edit.

export const accountClientMethods = [
  {
    "class": "C1",
    "method": "account/getOAuthProviderLoginStatus",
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
    "params": "AccountGetOAuthProviderLoginStatusParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "account/listWebSearchModels",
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
    "params": "AccountListWebSearchModelsParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "account/getQuotaHistory",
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
    "params": "AccountGetQuotaHistoryParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "account/authenticateProvider",
    "mutation": {
      "domain": "account",
      "kind": "op"
    },
    "opScope": {
      "domain": "account",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "AccountAuthenticateProviderParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C2",
    "method": "account/beginOAuthProviderLogin",
    "mutation": {
      "domain": "account",
      "kind": "op"
    },
    "opScope": {
      "domain": "account",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "AccountBeginOAuthProviderLoginParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C2",
    "method": "account/completeOAuthProviderLogin",
    "mutation": {
      "domain": "account",
      "kind": "op"
    },
    "opScope": {
      "domain": "account",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "AccountCompleteOAuthProviderLoginParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C2",
    "method": "account/cancelOAuthProviderLogin",
    "mutation": {
      "domain": "account",
      "kind": "op"
    },
    "opScope": {
      "domain": "account",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "AccountCancelOAuthProviderLoginParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C2",
    "method": "account/loginOAuthProvider",
    "mutation": {
      "domain": "account",
      "kind": "op"
    },
    "opScope": {
      "domain": "account",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "AccountLoginOAuthProviderParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C2",
    "method": "account/forgetProviderAuth",
    "mutation": {
      "domain": "account",
      "kind": "op"
    },
    "opScope": {
      "domain": "account",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "AccountForgetProviderAuthParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C2",
    "method": "account/updateProviderAccounts",
    "mutation": {
      "domain": "account",
      "kind": "op"
    },
    "opScope": {
      "domain": "account",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "AccountUpdateProviderAccountsParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C2",
    "method": "account/saveProviderApiKey",
    "mutation": {
      "domain": "account",
      "kind": "op"
    },
    "opScope": {
      "domain": "account",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "AccountSaveProviderApiKeyParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C2",
    "method": "account/saveCustomProvider",
    "mutation": {
      "domain": "account",
      "kind": "op"
    },
    "opScope": {
      "domain": "account",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "AccountSaveCustomProviderParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C2",
    "method": "account/saveCustomProviderKey",
    "mutation": {
      "domain": "account",
      "kind": "op"
    },
    "opScope": {
      "domain": "account",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "AccountSaveCustomProviderKeyParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C2",
    "method": "account/removeCustomProvider",
    "mutation": {
      "domain": "account",
      "kind": "op"
    },
    "opScope": {
      "domain": "account",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "AccountRemoveCustomProviderParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C2",
    "method": "account/updateCustomProviderModel",
    "mutation": {
      "domain": "account",
      "kind": "op"
    },
    "opScope": {
      "domain": "account",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "AccountUpdateCustomProviderModelParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C2",
    "method": "account/testCustomProvider",
    "mutation": {
      "domain": "account",
      "kind": "op"
    },
    "opScope": {
      "domain": "account",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "AccountTestCustomProviderParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C2",
    "method": "account/checkCustomProviderKeyEnv",
    "mutation": {
      "domain": "account",
      "kind": "op"
    },
    "opScope": {
      "domain": "account",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "AccountCheckCustomProviderKeyEnvParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C2",
    "method": "account/discoverCustomProviderModels",
    "mutation": {
      "domain": "account",
      "kind": "op"
    },
    "opScope": {
      "domain": "account",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "AccountDiscoverCustomProviderModelsParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C2",
    "method": "account/saveOpenAIUsageSessionKey",
    "mutation": {
      "domain": "account",
      "kind": "op"
    },
    "opScope": {
      "domain": "account",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "AccountSaveOpenAIUsageSessionKeyParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C2",
    "method": "account/consumeCodexRateLimitResetCredit",
    "mutation": {
      "domain": "account",
      "kind": "op"
    },
    "opScope": {
      "domain": "account",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "AccountConsumeCodexRateLimitResetCreditParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C2",
    "method": "account/refreshProviderSetup",
    "mutation": {
      "domain": "account",
      "kind": "op"
    },
    "opScope": {
      "domain": "account",
      "kind": "domain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "AccountRefreshProviderSetupParams",
    "result": "v2::feed::EmptyResult",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "localProvider/searchLocalProviderModels",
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
    "params": "LocalProviderSearchLocalProviderModelsParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "localProvider/inspectHuggingFaceModel",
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
    "params": "LocalProviderInspectHuggingFaceModelParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "localProvider/getLocalProviderModelDetails",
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
    "params": "LocalProviderGetLocalProviderModelDetailsParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "localProvider/installLocalProviderModel",
    "mutation": {
      "domain": "localProvider",
      "kind": "op"
    },
    "opScope": {
      "domain": "localProvider",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "LocalProviderInstallLocalProviderModelParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C2",
    "method": "localProvider/startLocalProviderInstallation",
    "mutation": {
      "domain": "localProvider",
      "kind": "op"
    },
    "opScope": {
      "domain": "localProvider",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "LocalProviderStartLocalProviderInstallationParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C2",
    "method": "localProvider/cancelLocalProviderInstallation",
    "mutation": {
      "domain": "localProvider",
      "kind": "op"
    },
    "opScope": {
      "domain": "localProvider",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "LocalProviderCancelLocalProviderInstallationParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C2",
    "method": "localProvider/discardLocalProviderInstallation",
    "mutation": {
      "domain": "localProvider",
      "kind": "op"
    },
    "opScope": {
      "domain": "localProvider",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "LocalProviderDiscardLocalProviderInstallationParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C2",
    "method": "localProvider/setLocalProviderIdleTtl",
    "mutation": {
      "domain": "localProvider",
      "kind": "op"
    },
    "opScope": {
      "domain": "localProvider",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "LocalProviderSetLocalProviderIdleTtlParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C2",
    "method": "localProvider/setLocalProviderContext",
    "mutation": {
      "domain": "localProvider",
      "kind": "op"
    },
    "opScope": {
      "domain": "localProvider",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "LocalProviderSetLocalProviderContextParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C2",
    "method": "localProvider/registerHuggingFaceModel",
    "mutation": {
      "domain": "localProvider",
      "kind": "op"
    },
    "opScope": {
      "domain": "localProvider",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh"
    ],
    "params": "LocalProviderRegisterHuggingFaceModelParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C2",
    "method": "localProvider/startLocalProviderModelMaintenance",
    "mutation": {
      "domain": "localProvider",
      "kind": "op"
    },
    "opScope": {
      "domain": "localProvider",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "LocalProviderStartLocalProviderModelMaintenanceParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C2",
    "method": "localProvider/deleteLocalProviderModel",
    "mutation": {
      "domain": "localProvider",
      "kind": "op"
    },
    "opScope": {
      "domain": "localProvider",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "LocalProviderDeleteLocalProviderModelParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C1",
    "method": "usage/getUsageDashboard",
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
    "params": "UsageGetUsageDashboardParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "usage/getUsageStats",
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
    "params": "UsageGetUsageStatsParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "usage/getUsageRequests",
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
    "params": "UsageGetUsageRequestsParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "update/getUpdateStatus",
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
    "params": "UpdateGetUpdateStatusParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "update/checkForUpdate",
    "mutation": {
      "domain": "update",
      "kind": "op"
    },
    "opScope": {
      "domain": "update",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "UpdateCheckForUpdateParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C2",
    "method": "update/runUpdateNow",
    "mutation": {
      "domain": "update",
      "kind": "op"
    },
    "opScope": {
      "domain": "update",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "UpdateRunUpdateNowParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C2",
    "method": "update/desktop/command",
    "mutation": {
      "domain": "update",
      "kind": "op"
    },
    "opScope": {
      "domain": "update",
      "kind": "domain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "v2::host::UpdateDesktopCommandParams",
    "result": "JsonValue",
    "scope": {
      "key": "update",
      "kind": "global"
    }
  },
  {
    "class": "C1",
    "method": "voice/getVoiceStatus",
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
    "params": "VoiceGetVoiceStatusParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "voice/toggleVoice",
    "mutation": {
      "domain": "voice",
      "kind": "op"
    },
    "opScope": {
      "domain": "voice",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "VoiceToggleVoiceParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C2",
    "method": "voice/transcribeAudio",
    "mutation": {
      "domain": "voice",
      "kind": "op"
    },
    "opScope": {
      "domain": "voice",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "VoiceTranscribeAudioParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "key": "voice",
      "kind": "threadOrGlobal"
    }
  },
  {
    "class": "C2",
    "method": "voice/prepareTranscription",
    "mutation": {
      "domain": "voice",
      "kind": "op"
    },
    "opScope": {
      "domain": "voice",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "VoicePrepareTranscriptionParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C1",
    "method": "tidy/getTidyEngineStatus",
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
    "params": "TidyGetTidyEngineStatusParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "tidy/getTidyInstallStatus",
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
    "params": "TidyGetTidyInstallStatusParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "skills/skillsStatus",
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
    "params": "SkillsSkillsStatusParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "skills/skillContent",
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
    "params": "SkillsSkillContentParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "skills/getDisabledSkills",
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
    "params": "SkillsGetDisabledSkillsParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "skills/addSkill",
    "mutation": {
      "domain": "skills",
      "kind": "op"
    },
    "opScope": {
      "domain": "skills",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "SkillsAddSkillParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C2",
    "method": "skills/saveSkill",
    "mutation": {
      "domain": "skills",
      "kind": "op"
    },
    "opScope": {
      "domain": "skills",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "SkillsSaveSkillParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C2",
    "method": "skills/removeSkill",
    "mutation": {
      "domain": "skills",
      "kind": "op"
    },
    "opScope": {
      "domain": "skills",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "SkillsRemoveSkillParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C2",
    "method": "skills/reloadSkills",
    "mutation": {
      "domain": "skills",
      "kind": "op"
    },
    "opScope": {
      "domain": "skills",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "SkillsReloadSkillsParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C2",
    "method": "skills/setDisabledSkills",
    "mutation": {
      "domain": "skills",
      "kind": "op"
    },
    "opScope": {
      "domain": "skills",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "SkillsSetDisabledSkillsParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C2",
    "method": "skills/setSkillEnabled",
    "mutation": {
      "domain": "skills",
      "kind": "op"
    },
    "opScope": {
      "domain": "skills",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "SkillsSetSkillEnabledParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C1",
    "method": "plugins/pluginsStatus",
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
    "params": "PluginsPluginsStatusParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "plugins/addPlugin",
    "mutation": {
      "domain": "plugins",
      "kind": "op"
    },
    "opScope": {
      "domain": "plugins",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "PluginsAddPluginParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C2",
    "method": "plugins/updatePlugin",
    "mutation": {
      "domain": "plugins",
      "kind": "op"
    },
    "opScope": {
      "domain": "plugins",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "PluginsUpdatePluginParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C2",
    "method": "plugins/setPluginEnabled",
    "mutation": {
      "domain": "plugins",
      "kind": "op"
    },
    "opScope": {
      "domain": "plugins",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "PluginsSetPluginEnabledParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C2",
    "method": "plugins/removePlugin",
    "mutation": {
      "domain": "plugins",
      "kind": "op"
    },
    "opScope": {
      "domain": "plugins",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "PluginsRemovePluginParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C2",
    "method": "plugins/reloadPlugins",
    "mutation": {
      "domain": "plugins",
      "kind": "op"
    },
    "opScope": {
      "domain": "plugins",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "PluginsReloadPluginsParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C1",
    "method": "tools/toolsStatus",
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
    "params": "ToolsToolsStatusParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "memory/memoryControl",
    "mutation": {
      "domain": "memory",
      "kind": "op"
    },
    "opScope": {
      "domain": "memory",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "MemoryMemoryControlParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C2",
    "method": "memory/recall",
    "mutation": {
      "domain": "memory",
      "kind": "op"
    },
    "opScope": {
      "domain": "memory",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "MemoryRecallParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C2",
    "method": "diagnostics/runDoctor",
    "mutation": {
      "domain": "diagnostics",
      "kind": "op"
    },
    "opScope": {
      "domain": "diagnostics",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "DiagnosticsRunDoctorParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  }
] as const;
