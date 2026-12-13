// Generated from the Rust crates easyhub-protocol and easyhub-app-protocol
// (cargo test -p easyhub-app-protocol with EASYHUB_UPDATE_PROTOCOL_GOLDEN=1). Do not edit.

export const configClientMethods = [
  {
    "class": "C1",
    "method": "config/getAutoClear",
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
    "params": "ConfigGetAutoClearParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "key": "config",
      "kind": "threadOrSharedRead"
    }
  },
  {
    "class": "C1",
    "method": "config/getCacheWarmingSettings",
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
    "params": "ConfigGetCacheWarmingSettingsParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "key": "config",
      "kind": "threadOrSharedRead"
    }
  },
  {
    "class": "C1",
    "method": "config/getCompactionSettings",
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
    "params": "ConfigGetCompactionSettingsParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "key": "config",
      "kind": "threadOrSharedRead"
    }
  },
  {
    "class": "C1",
    "method": "config/getDeveloperSettings",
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
    "params": "ConfigGetDeveloperSettingsParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "key": "config",
      "kind": "threadOrSharedRead"
    }
  },
  {
    "class": "C1",
    "method": "config/getOutputStyle",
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
    "params": "ConfigGetOutputStyleParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "key": "config",
      "kind": "threadOrSharedRead"
    }
  },
  {
    "class": "C1",
    "method": "config/getOrchestrationMode",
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
    "params": "ConfigGetOrchestrationModeParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "key": "config",
      "kind": "threadOrSharedRead"
    }
  },
  {
    "class": "C1",
    "method": "config/getConfiguredOrchestrationMode",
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
    "params": "ConfigGetConfiguredOrchestrationModeParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "key": "config",
      "kind": "threadOrSharedRead"
    }
  },
  {
    "class": "C1",
    "method": "config/getProfile",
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
    "params": "ConfigGetProfileParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "key": "config",
      "kind": "threadOrSharedRead"
    }
  },
  {
    "class": "C1",
    "method": "config/getRecapSettings",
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
    "params": "ConfigGetRecapSettingsParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "key": "config",
      "kind": "threadOrSharedRead"
    }
  },
  {
    "class": "C1",
    "method": "config/getSessionTitleSettings",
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
    "params": "ConfigGetSessionTitleSettingsParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "key": "config",
      "kind": "threadOrSharedRead"
    }
  },
  {
    "class": "C1",
    "method": "config/getHeartbeatSettings",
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
    "params": "ConfigGetHeartbeatSettingsParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "key": "config",
      "kind": "threadOrSharedRead"
    }
  },
  {
    "class": "C1",
    "method": "config/getReactionSettings",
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
    "params": "ConfigGetReactionSettingsParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "key": "config",
      "kind": "threadOrSharedRead"
    }
  },
  {
    "class": "C1",
    "method": "config/getSystemShell",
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
    "params": "ConfigGetSystemShellParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "key": "config",
      "kind": "threadOrSharedRead"
    }
  },
  {
    "class": "C1",
    "method": "config/getTheme",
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
    "params": "ConfigGetThemeParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "key": "config",
      "kind": "threadOrSharedRead"
    }
  },
  {
    "class": "C1",
    "method": "config/getToolModuleSettings",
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
    "params": "ConfigGetToolModuleSettingsParams",
    "result": "easyhub_protocol::ToolModuleSettings",
    "scope": {
      "field": "threadId",
      "key": "config",
      "kind": "threadOrSharedRead"
    }
  },
  {
    "class": "C1",
    "method": "config/getUpdateSettings",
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
    "params": "ConfigGetUpdateSettingsParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "key": "config",
      "kind": "threadOrSharedRead"
    }
  },
  {
    "class": "C1",
    "method": "config/getWorktreeSettings",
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
    "params": "ConfigGetWorktreeSettingsParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "key": "config",
      "kind": "threadOrSharedRead"
    }
  },
  {
    "class": "C1",
    "method": "config/listOutputStyles",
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
    "params": "ConfigListOutputStylesParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "key": "config",
      "kind": "threadOrSharedRead"
    }
  },
  {
    "class": "C1",
    "method": "config/getNetworkProxy",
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
    "params": "ConfigGetNetworkProxyParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "key": "config",
      "kind": "threadOrSharedRead"
    }
  },
  {
    "class": "C1",
    "method": "config/testNetworkProxy",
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
    "params": "ConfigTestNetworkProxyParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "key": "config",
      "kind": "threadOrSharedRead"
    }
  },
  {
    "class": "C1",
    "method": "config/getWorkflowPack",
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
    "params": "ConfigGetWorkflowPackParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "key": "config",
      "kind": "threadOrSharedRead"
    }
  },
  {
    "class": "C1",
    "method": "config/isSetupRequestActive",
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
    "params": "ConfigIsSetupRequestActiveParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "key": "config",
      "kind": "threadOrSharedRead"
    }
  },
  {
    "class": "C2",
    "method": "config/setAutoUpdate",
    "mutation": {
      "domain": "config",
      "kind": "op"
    },
    "opScope": {
      "domain": "config",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "ConfigSetAutoUpdateParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "key": "config",
      "kind": "threadOrGlobal"
    }
  },
  {
    "class": "C2",
    "method": "config/setCacheWarmingEnabled",
    "mutation": {
      "domain": "config",
      "kind": "op"
    },
    "opScope": {
      "domain": "config",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "ConfigSetCacheWarmingEnabledParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "key": "config",
      "kind": "threadOrGlobal"
    }
  },
  {
    "class": "C2",
    "method": "config/setRecapEnabled",
    "mutation": {
      "domain": "config",
      "kind": "op"
    },
    "opScope": {
      "domain": "config",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "ConfigSetRecapEnabledParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "key": "config",
      "kind": "threadOrGlobal"
    }
  },
  {
    "class": "C2",
    "method": "config/setAiSessionTitles",
    "mutation": {
      "domain": "config",
      "kind": "op"
    },
    "opScope": {
      "domain": "config",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "ConfigSetAiSessionTitlesParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "key": "config",
      "kind": "threadOrGlobal"
    }
  },
  {
    "class": "C2",
    "method": "config/setHeartbeatEnabled",
    "mutation": {
      "domain": "config",
      "kind": "op"
    },
    "opScope": {
      "domain": "config",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "ConfigSetHeartbeatEnabledParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "key": "config",
      "kind": "threadOrGlobal"
    }
  },
  {
    "class": "C2",
    "method": "config/setReactionsEnabled",
    "mutation": {
      "domain": "config",
      "kind": "op"
    },
    "opScope": {
      "domain": "config",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "ConfigSetReactionsEnabledParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "key": "config",
      "kind": "threadOrGlobal"
    }
  },
  {
    "class": "C2",
    "method": "config/setWebSearchEnabled",
    "mutation": {
      "domain": "config",
      "kind": "op"
    },
    "opScope": {
      "domain": "config",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "ConfigSetWebSearchEnabledParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "key": "config",
      "kind": "threadOrGlobal"
    }
  },
  {
    "class": "C2",
    "method": "config/setMemoryToolsEnabled",
    "mutation": {
      "domain": "config",
      "kind": "op"
    },
    "opScope": {
      "domain": "config",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "ConfigSetMemoryToolsEnabledParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "key": "config",
      "kind": "threadOrGlobal"
    }
  },
  {
    "class": "C2",
    "method": "config/setAutoClear",
    "mutation": {
      "domain": "config",
      "kind": "op"
    },
    "opScope": {
      "domain": "config",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "ConfigSetAutoClearParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "key": "config",
      "kind": "threadOrGlobal"
    }
  },
  {
    "class": "C2",
    "method": "config/setCompactionSettings",
    "mutation": {
      "domain": "config",
      "kind": "op"
    },
    "opScope": {
      "domain": "config",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "ConfigSetCompactionSettingsParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "key": "config",
      "kind": "threadOrGlobal"
    }
  },
  {
    "class": "C2",
    "method": "config/setDeveloperOption",
    "mutation": {
      "domain": "config",
      "kind": "op"
    },
    "opScope": {
      "domain": "config",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "ConfigSetDeveloperOptionParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "key": "config",
      "kind": "threadOrGlobal"
    }
  },
  {
    "class": "C2",
    "method": "config/setProfile",
    "mutation": {
      "domain": "config",
      "kind": "op"
    },
    "opScope": {
      "domain": "config",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "ConfigSetProfileParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "key": "config",
      "kind": "threadOrGlobal"
    }
  },
  {
    "class": "C2",
    "method": "config/setHeartbeatInterval",
    "mutation": {
      "domain": "config",
      "kind": "op"
    },
    "opScope": {
      "domain": "config",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "ConfigSetHeartbeatIntervalParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "key": "config",
      "kind": "threadOrGlobal"
    }
  },
  {
    "class": "C2",
    "method": "config/setSystemShell",
    "mutation": {
      "domain": "config",
      "kind": "op"
    },
    "opScope": {
      "domain": "config",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "ConfigSetSystemShellParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "key": "config",
      "kind": "threadOrGlobal"
    }
  },
  {
    "class": "C2",
    "method": "config/setTheme",
    "mutation": {
      "domain": "config",
      "kind": "op"
    },
    "opScope": {
      "domain": "config",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "ConfigSetThemeParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "key": "config",
      "kind": "threadOrGlobal"
    }
  },
  {
    "class": "C2",
    "method": "config/setWebSearchRoute",
    "mutation": {
      "domain": "config",
      "kind": "op"
    },
    "opScope": {
      "domain": "config",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "ConfigSetWebSearchRouteParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "key": "config",
      "kind": "threadOrGlobal"
    }
  },
  {
    "class": "C2",
    "method": "config/setAutoEffortBase",
    "mutation": {
      "domain": "config",
      "kind": "op"
    },
    "opScope": {
      "domain": "config",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "ConfigSetAutoEffortBaseParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "key": "config",
      "kind": "threadOrGlobal"
    }
  },
  {
    "class": "C2",
    "method": "config/setBuiltinToolEnabled",
    "mutation": {
      "domain": "config",
      "kind": "op"
    },
    "opScope": {
      "domain": "config",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "ConfigSetBuiltinToolEnabledParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "key": "config",
      "kind": "threadOrGlobal"
    }
  },
  {
    "class": "C2",
    "method": "config/installBuiltinFeature",
    "mutation": {
      "domain": "config",
      "kind": "op"
    },
    "opScope": {
      "domain": "config",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "ConfigInstallBuiltinFeatureParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "key": "config",
      "kind": "threadOrGlobal"
    }
  },
  {
    "class": "C2",
    "method": "config/setWorktreeSettings",
    "mutation": {
      "domain": "config",
      "kind": "op"
    },
    "opScope": {
      "domain": "config",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "ConfigSetWorktreeSettingsParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "key": "config",
      "kind": "threadOrGlobal"
    }
  },
  {
    "class": "C2",
    "method": "config/setNetworkProxy",
    "mutation": {
      "domain": "config",
      "kind": "op"
    },
    "opScope": {
      "domain": "config",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "ConfigSetNetworkProxyParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "key": "config",
      "kind": "threadOrGlobal"
    }
  },
  {
    "class": "C2",
    "method": "config/saveWorkflowPack",
    "mutation": {
      "domain": "config",
      "kind": "op"
    },
    "opScope": {
      "domain": "config",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "ConfigSaveWorkflowPackParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "key": "config",
      "kind": "threadOrGlobal"
    }
  },
  {
    "class": "C2",
    "method": "config/createWorkflow",
    "mutation": {
      "domain": "config",
      "kind": "op"
    },
    "opScope": {
      "domain": "config",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "ConfigCreateWorkflowParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "key": "config",
      "kind": "threadOrGlobal"
    }
  },
  {
    "class": "C2",
    "method": "config/deleteWorkflow",
    "mutation": {
      "domain": "config",
      "kind": "op"
    },
    "opScope": {
      "domain": "config",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "ConfigDeleteWorkflowParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "key": "config",
      "kind": "threadOrGlobal"
    }
  },
  {
    "class": "C2",
    "method": "config/setModelPreferences",
    "mutation": {
      "domain": "config",
      "kind": "op"
    },
    "opScope": {
      "domain": "config",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "ConfigSetModelPreferencesParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "key": "config",
      "kind": "threadOrGlobal"
    }
  },
  {
    "class": "C2",
    "method": "config/skipOnboarding",
    "mutation": {
      "domain": "config",
      "kind": "op"
    },
    "opScope": {
      "domain": "config",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "ConfigSkipOnboardingParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "key": "config",
      "kind": "threadOrGlobal"
    }
  },
  {
    "class": "C2",
    "method": "config/completeOnboarding",
    "mutation": {
      "domain": "config",
      "kind": "op"
    },
    "opScope": {
      "domain": "config",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "ConfigCompleteOnboardingParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "key": "config",
      "kind": "threadOrGlobal"
    }
  },
  {
    "class": "C2",
    "method": "config/saveStarterGuideState",
    "mutation": {
      "domain": "config",
      "kind": "op"
    },
    "opScope": {
      "domain": "config",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "ConfigSaveStarterGuideStateParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "key": "config",
      "kind": "threadOrGlobal"
    }
  },
  {
    "class": "C2",
    "method": "config/claimSetupRequest",
    "mutation": {
      "domain": "config",
      "kind": "op"
    },
    "opScope": {
      "domain": "config",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "ConfigClaimSetupRequestParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "key": "config",
      "kind": "threadOrGlobal"
    }
  },
  {
    "class": "C2",
    "method": "config/completeSetupRequest",
    "mutation": {
      "domain": "config",
      "kind": "op"
    },
    "opScope": {
      "domain": "config",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "ConfigCompleteSetupRequestParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "key": "config",
      "kind": "threadOrGlobal"
    }
  },
  {
    "class": "C2",
    "method": "config/setExtensionScope",
    "mutation": {
      "domain": "config",
      "kind": "op"
    },
    "opScope": {
      "domain": "config",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "ConfigSetExtensionScopeParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "key": "config",
      "kind": "threadOrGlobal"
    }
  },
  {
    "class": "C1",
    "method": "config/read",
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
    "params": "v2::config::ConfigReadParams",
    "result": "v2::config::ConfigReadResponse",
    "scope": {
      "key": "config",
      "kind": "sharedRead"
    }
  },
  {
    "class": "C2",
    "method": "config/value/write",
    "mutation": {
      "domain": "config",
      "kind": "op"
    },
    "opScope": {
      "domain": "config",
      "kind": "domain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "v2::config::ConfigValueWriteParams",
    "result": "v2::config::ConfigWriteResponse",
    "scope": {
      "key": "config",
      "kind": "global"
    }
  },
  {
    "class": "C2",
    "method": "config/batchWrite",
    "mutation": {
      "domain": "config",
      "kind": "op"
    },
    "opScope": {
      "domain": "config",
      "kind": "domain"
    },
    "origins": [
      "local",
      "ssh"
    ],
    "params": "v2::config::ConfigBatchWriteParams",
    "result": "v2::config::ConfigWriteResponse",
    "scope": {
      "key": "config",
      "kind": "global"
    }
  }
] as const;
