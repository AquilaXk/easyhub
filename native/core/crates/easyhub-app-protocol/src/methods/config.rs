//! Configuration client methods.

macro_rules! rows {
    ($cb:ident ! (@acc { $($acc:tt)* } $rest:tt)) => {
        $cb!(@acc {
            $($acc)*
            /// Today's session read action `getAutoClear`.
            ConfigGetAutoClear => "config/getAutoClear" {
                params: ConfigGetAutoClearParams,
                result: JsonValue,
                scope: thread_or_shared_read(thread_id, "config"),
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Today's session read action `getCacheWarmingSettings`.
            ConfigGetCacheWarmingSettings => "config/getCacheWarmingSettings" {
                params: ConfigGetCacheWarmingSettingsParams,
                result: JsonValue,
                scope: thread_or_shared_read(thread_id, "config"),
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Today's session read action `getCompactionSettings`.
            ConfigGetCompactionSettings => "config/getCompactionSettings" {
                params: ConfigGetCompactionSettingsParams,
                result: JsonValue,
                scope: thread_or_shared_read(thread_id, "config"),
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Today's session read action `getDeveloperSettings`.
            ConfigGetDeveloperSettings => "config/getDeveloperSettings" {
                params: ConfigGetDeveloperSettingsParams,
                result: JsonValue,
                scope: thread_or_shared_read(thread_id, "config"),
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Today's session read action `getOutputStyle`.
            ConfigGetOutputStyle => "config/getOutputStyle" {
                params: ConfigGetOutputStyleParams,
                result: JsonValue,
                scope: thread_or_shared_read(thread_id, "config"),
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Today's session read action `getOrchestrationMode`.
            ConfigGetOrchestrationMode => "config/getOrchestrationMode" {
                params: ConfigGetOrchestrationModeParams,
                result: JsonValue,
                scope: thread_or_shared_read(thread_id, "config"),
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Today's session read action `getConfiguredOrchestrationMode`.
            ConfigGetConfiguredOrchestrationMode => "config/getConfiguredOrchestrationMode" {
                params: ConfigGetConfiguredOrchestrationModeParams,
                result: JsonValue,
                scope: thread_or_shared_read(thread_id, "config"),
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Today's session read action `getProfile`.
            ConfigGetProfile => "config/getProfile" {
                params: ConfigGetProfileParams,
                result: JsonValue,
                scope: thread_or_shared_read(thread_id, "config"),
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Today's session read action `getRecapSettings`.
            ConfigGetRecapSettings => "config/getRecapSettings" {
                params: ConfigGetRecapSettingsParams,
                result: JsonValue,
                scope: thread_or_shared_read(thread_id, "config"),
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Today's session read action `getSessionTitleSettings`.
            ConfigGetSessionTitleSettings => "config/getSessionTitleSettings" {
                params: ConfigGetSessionTitleSettingsParams,
                result: JsonValue,
                scope: thread_or_shared_read(thread_id, "config"),
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Today's session read action `getHeartbeatSettings`.
            ConfigGetHeartbeatSettings => "config/getHeartbeatSettings" {
                params: ConfigGetHeartbeatSettingsParams,
                result: JsonValue,
                scope: thread_or_shared_read(thread_id, "config"),
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Today's session read action `getReactionSettings`.
            ConfigGetReactionSettings => "config/getReactionSettings" {
                params: ConfigGetReactionSettingsParams,
                result: JsonValue,
                scope: thread_or_shared_read(thread_id, "config"),
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Today's session read action `getSystemShell`.
            ConfigGetSystemShell => "config/getSystemShell" {
                params: ConfigGetSystemShellParams,
                result: JsonValue,
                scope: thread_or_shared_read(thread_id, "config"),
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Today's session read action `getTheme`.
            ConfigGetTheme => "config/getTheme" {
                params: ConfigGetThemeParams,
                result: JsonValue,
                scope: thread_or_shared_read(thread_id, "config"),
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Today's session read action `getToolModuleSettings`.
            ConfigGetToolModuleSettings => "config/getToolModuleSettings" {
                params: ConfigGetToolModuleSettingsParams,
                result: easyhub_protocol::ToolModuleSettings,
                scope: thread_or_shared_read(thread_id, "config"),
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Today's session read action `getUpdateSettings`.
            ConfigGetUpdateSettings => "config/getUpdateSettings" {
                params: ConfigGetUpdateSettingsParams,
                result: JsonValue,
                scope: thread_or_shared_read(thread_id, "config"),
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Today's session read action `getWorktreeSettings`.
            ConfigGetWorktreeSettings => "config/getWorktreeSettings" {
                params: ConfigGetWorktreeSettingsParams,
                result: JsonValue,
                scope: thread_or_shared_read(thread_id, "config"),
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Today's session read action `listOutputStyles`.
            ConfigListOutputStyles => "config/listOutputStyles" {
                params: ConfigListOutputStylesParams,
                result: JsonValue,
                scope: thread_or_shared_read(thread_id, "config"),
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Today's session read action `getNetworkProxy`.
            ConfigGetNetworkProxy => "config/getNetworkProxy" {
                params: ConfigGetNetworkProxyParams,
                result: JsonValue,
                scope: thread_or_shared_read(thread_id, "config"),
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Today's session read action `testNetworkProxy`.
            ConfigTestNetworkProxy => "config/testNetworkProxy" {
                params: ConfigTestNetworkProxyParams,
                result: JsonValue,
                scope: thread_or_shared_read(thread_id, "config"),
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Today's session read action `getWorkflowPack`.
            ConfigGetWorkflowPack => "config/getWorkflowPack" {
                params: ConfigGetWorkflowPackParams,
                result: JsonValue,
                scope: thread_or_shared_read(thread_id, "config"),
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Today's session read action `isSetupRequestActive`.
            ConfigIsSetupRequestActive => "config/isSetupRequestActive" {
                params: ConfigIsSetupRequestActiveParams,
                result: JsonValue,
                scope: thread_or_shared_read(thread_id, "config"),
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `setAutoUpdate`.
            ConfigSetAutoUpdate => "config/setAutoUpdate" {
                params: ConfigSetAutoUpdateParams,
                result: JsonValue,
                scope: thread_or_global(thread_id, "config"),
                class: C2,
                mutation: op(Config),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `setCacheWarmingEnabled`.
            ConfigSetCacheWarmingEnabled => "config/setCacheWarmingEnabled" {
                params: ConfigSetCacheWarmingEnabledParams,
                result: JsonValue,
                scope: thread_or_global(thread_id, "config"),
                class: C2,
                mutation: op(Config),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `setRecapEnabled`.
            ConfigSetRecapEnabled => "config/setRecapEnabled" {
                params: ConfigSetRecapEnabledParams,
                result: JsonValue,
                scope: thread_or_global(thread_id, "config"),
                class: C2,
                mutation: op(Config),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `setAiSessionTitles`.
            ConfigSetAiSessionTitles => "config/setAiSessionTitles" {
                params: ConfigSetAiSessionTitlesParams,
                result: JsonValue,
                scope: thread_or_global(thread_id, "config"),
                class: C2,
                mutation: op(Config),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `setHeartbeatEnabled`.
            ConfigSetHeartbeatEnabled => "config/setHeartbeatEnabled" {
                params: ConfigSetHeartbeatEnabledParams,
                result: JsonValue,
                scope: thread_or_global(thread_id, "config"),
                class: C2,
                mutation: op(Config),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `setReactionsEnabled`.
            ConfigSetReactionsEnabled => "config/setReactionsEnabled" {
                params: ConfigSetReactionsEnabledParams,
                result: JsonValue,
                scope: thread_or_global(thread_id, "config"),
                class: C2,
                mutation: op(Config),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `setWebSearchEnabled`.
            ConfigSetWebSearchEnabled => "config/setWebSearchEnabled" {
                params: ConfigSetWebSearchEnabledParams,
                result: JsonValue,
                scope: thread_or_global(thread_id, "config"),
                class: C2,
                mutation: op(Config),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `setMemoryToolsEnabled`.
            ConfigSetMemoryToolsEnabled => "config/setMemoryToolsEnabled" {
                params: ConfigSetMemoryToolsEnabledParams,
                result: JsonValue,
                scope: thread_or_global(thread_id, "config"),
                class: C2,
                mutation: op(Config),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `setAutoClear`.
            ConfigSetAutoClear => "config/setAutoClear" {
                params: ConfigSetAutoClearParams,
                result: JsonValue,
                scope: thread_or_global(thread_id, "config"),
                class: C2,
                mutation: op(Config),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `setCompactionSettings`.
            ConfigSetCompactionSettings => "config/setCompactionSettings" {
                params: ConfigSetCompactionSettingsParams,
                result: JsonValue,
                scope: thread_or_global(thread_id, "config"),
                class: C2,
                mutation: op(Config),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `setDeveloperOption`.
            ConfigSetDeveloperOption => "config/setDeveloperOption" {
                params: ConfigSetDeveloperOptionParams,
                result: JsonValue,
                scope: thread_or_global(thread_id, "config"),
                class: C2,
                mutation: op(Config),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `setProfile`.
            ConfigSetProfile => "config/setProfile" {
                params: ConfigSetProfileParams,
                result: JsonValue,
                scope: thread_or_global(thread_id, "config"),
                class: C2,
                mutation: op(Config),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `setHeartbeatInterval`.
            ConfigSetHeartbeatInterval => "config/setHeartbeatInterval" {
                params: ConfigSetHeartbeatIntervalParams,
                result: JsonValue,
                scope: thread_or_global(thread_id, "config"),
                class: C2,
                mutation: op(Config),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `setSystemShell`.
            ConfigSetSystemShell => "config/setSystemShell" {
                params: ConfigSetSystemShellParams,
                result: JsonValue,
                scope: thread_or_global(thread_id, "config"),
                class: C2,
                mutation: op(Config),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `setTheme`.
            ConfigSetTheme => "config/setTheme" {
                params: ConfigSetThemeParams,
                result: JsonValue,
                scope: thread_or_global(thread_id, "config"),
                class: C2,
                mutation: op(Config),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `setWebSearchRoute`.
            ConfigSetWebSearchRoute => "config/setWebSearchRoute" {
                params: ConfigSetWebSearchRouteParams,
                result: JsonValue,
                scope: thread_or_global(thread_id, "config"),
                class: C2,
                mutation: op(Config),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `setAutoEffortBase`.
            ConfigSetAutoEffortBase => "config/setAutoEffortBase" {
                params: ConfigSetAutoEffortBaseParams,
                result: JsonValue,
                scope: thread_or_global(thread_id, "config"),
                class: C2,
                mutation: op(Config),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `setBuiltinToolEnabled`.
            ConfigSetBuiltinToolEnabled => "config/setBuiltinToolEnabled" {
                params: ConfigSetBuiltinToolEnabledParams,
                result: JsonValue,
                scope: thread_or_global(thread_id, "config"),
                class: C2,
                mutation: op(Config),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `installBuiltinFeature`.
            ConfigInstallBuiltinFeature => "config/installBuiltinFeature" {
                params: ConfigInstallBuiltinFeatureParams,
                result: JsonValue,
                scope: thread_or_global(thread_id, "config"),
                class: C2,
                mutation: op(Config),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `setWorktreeSettings`.
            ConfigSetWorktreeSettings => "config/setWorktreeSettings" {
                params: ConfigSetWorktreeSettingsParams,
                result: JsonValue,
                scope: thread_or_global(thread_id, "config"),
                class: C2,
                mutation: op(Config),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `setNetworkProxy`.
            ConfigSetNetworkProxy => "config/setNetworkProxy" {
                params: ConfigSetNetworkProxyParams,
                result: JsonValue,
                scope: thread_or_global(thread_id, "config"),
                class: C2,
                mutation: op(Config),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `saveWorkflowPack`.
            ConfigSaveWorkflowPack => "config/saveWorkflowPack" {
                params: ConfigSaveWorkflowPackParams,
                result: JsonValue,
                scope: thread_or_global(thread_id, "config"),
                class: C2,
                mutation: op(Config),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `createWorkflow`.
            ConfigCreateWorkflow => "config/createWorkflow" {
                params: ConfigCreateWorkflowParams,
                result: JsonValue,
                scope: thread_or_global(thread_id, "config"),
                class: C2,
                mutation: op(Config),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `deleteWorkflow`.
            ConfigDeleteWorkflow => "config/deleteWorkflow" {
                params: ConfigDeleteWorkflowParams,
                result: JsonValue,
                scope: thread_or_global(thread_id, "config"),
                class: C2,
                mutation: op(Config),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `setModelPreferences`.
            ConfigSetModelPreferences => "config/setModelPreferences" {
                params: ConfigSetModelPreferencesParams,
                result: JsonValue,
                scope: thread_or_global(thread_id, "config"),
                class: C2,
                mutation: op(Config),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `skipOnboarding`.
            ConfigSkipOnboarding => "config/skipOnboarding" {
                params: ConfigSkipOnboardingParams,
                result: JsonValue,
                scope: thread_or_global(thread_id, "config"),
                class: C2,
                mutation: op(Config),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `completeOnboarding`.
            ConfigCompleteOnboarding => "config/completeOnboarding" {
                params: ConfigCompleteOnboardingParams,
                result: JsonValue,
                scope: thread_or_global(thread_id, "config"),
                class: C2,
                mutation: op(Config),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `saveStarterGuideState`.
            ConfigSaveStarterGuideState => "config/saveStarterGuideState" {
                params: ConfigSaveStarterGuideStateParams,
                result: JsonValue,
                scope: thread_or_global(thread_id, "config"),
                class: C2,
                mutation: op(Config),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `claimSetupRequest`.
            ConfigClaimSetupRequest => "config/claimSetupRequest" {
                params: ConfigClaimSetupRequestParams,
                result: JsonValue,
                scope: thread_or_global(thread_id, "config"),
                class: C2,
                mutation: op(Config),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `completeSetupRequest`.
            ConfigCompleteSetupRequest => "config/completeSetupRequest" {
                params: ConfigCompleteSetupRequestParams,
                result: JsonValue,
                scope: thread_or_global(thread_id, "config"),
                class: C2,
                mutation: op(Config),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `setExtensionScope`.
            ConfigSetExtensionScope => "config/setExtensionScope" {
                params: ConfigSetExtensionScopeParams,
                result: JsonValue,
                scope: thread_or_global(thread_id, "config"),
                class: C2,
                mutation: op(Config),
                origins: [Local, Ssh, Relay],
            },
            /// Raw config read (non-subscribed tools).
            ConfigRead => "config/read" {
                params: v2::config::ConfigReadParams,
                result: v2::config::ConfigReadResponse,
                scope: shared_read("config"),
                class: C1,
                mutation: none,
                origins: [Local, Ssh],
            },
            /// One typed key write.
            ConfigValueWrite => "config/value/write" {
                params: v2::config::ConfigValueWriteParams,
                result: v2::config::ConfigWriteResponse,
                scope: global("config"),
                class: C2,
                mutation: op(Config),
                origins: [Local, Ssh, Relay],
            },
            /// Several key writes in one transaction.
            ConfigBatchWrite => "config/batchWrite" {
                params: v2::config::ConfigBatchWriteParams,
                result: v2::config::ConfigWriteResponse,
                scope: global("config"),
                class: C2,
                mutation: op(Config),
                origins: [Local, Ssh],
            },
        } $rest);
    };
}

pub(super) use rows;
