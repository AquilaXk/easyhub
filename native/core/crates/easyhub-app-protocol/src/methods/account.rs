//! Account, local provider, usage, update, voice, tidy, skills, plugins, tools, memory, and diagnostics client methods.

macro_rules! rows {
    ($cb:ident ! (@acc { $($acc:tt)* } $rest:tt)) => {
        $cb!(@acc {
            $($acc)*
            /// Today's session read action `getOAuthProviderLoginStatus`.
            AccountGetOAuthProviderLoginStatus => "account/getOAuthProviderLoginStatus" {
                params: AccountGetOAuthProviderLoginStatusParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Today's session read action `listWebSearchModels`.
            AccountListWebSearchModels => "account/listWebSearchModels" {
                params: AccountListWebSearchModelsParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Today's session read action `getQuotaHistory`.
            AccountGetQuotaHistory => "account/getQuotaHistory" {
                params: AccountGetQuotaHistoryParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `authenticateProvider`.
            AccountAuthenticateProvider => "account/authenticateProvider" {
                params: AccountAuthenticateProviderParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Account),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `beginOAuthProviderLogin`.
            AccountBeginOAuthProviderLogin => "account/beginOAuthProviderLogin" {
                params: AccountBeginOAuthProviderLoginParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Account),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `completeOAuthProviderLogin`.
            AccountCompleteOAuthProviderLogin => "account/completeOAuthProviderLogin" {
                params: AccountCompleteOAuthProviderLoginParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Account),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `cancelOAuthProviderLogin`.
            AccountCancelOAuthProviderLogin => "account/cancelOAuthProviderLogin" {
                params: AccountCancelOAuthProviderLoginParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Account),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `loginOAuthProvider`.
            AccountLoginOAuthProvider => "account/loginOAuthProvider" {
                params: AccountLoginOAuthProviderParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Account),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `forgetProviderAuth`.
            AccountForgetProviderAuth => "account/forgetProviderAuth" {
                params: AccountForgetProviderAuthParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Account),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `updateProviderAccounts`.
            AccountUpdateProviderAccounts => "account/updateProviderAccounts" {
                params: AccountUpdateProviderAccountsParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Account),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `saveProviderApiKey`.
            AccountSaveProviderApiKey => "account/saveProviderApiKey" {
                params: AccountSaveProviderApiKeyParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Account),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `saveCustomProvider`.
            AccountSaveCustomProvider => "account/saveCustomProvider" {
                params: AccountSaveCustomProviderParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Account),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `saveCustomProviderKey`.
            AccountSaveCustomProviderKey => "account/saveCustomProviderKey" {
                params: AccountSaveCustomProviderKeyParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Account),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `removeCustomProvider`.
            AccountRemoveCustomProvider => "account/removeCustomProvider" {
                params: AccountRemoveCustomProviderParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Account),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `updateCustomProviderModel`.
            AccountUpdateCustomProviderModel => "account/updateCustomProviderModel" {
                params: AccountUpdateCustomProviderModelParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Account),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `testCustomProvider`.
            AccountTestCustomProvider => "account/testCustomProvider" {
                params: AccountTestCustomProviderParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Account),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `checkCustomProviderKeyEnv`.
            AccountCheckCustomProviderKeyEnv => "account/checkCustomProviderKeyEnv" {
                params: AccountCheckCustomProviderKeyEnvParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Account),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `discoverCustomProviderModels`.
            AccountDiscoverCustomProviderModels => "account/discoverCustomProviderModels" {
                params: AccountDiscoverCustomProviderModelsParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Account),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `saveOpenAIUsageSessionKey`.
            AccountSaveOpenAIUsageSessionKey => "account/saveOpenAIUsageSessionKey" {
                params: AccountSaveOpenAIUsageSessionKeyParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Account),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `consumeCodexRateLimitResetCredit`.
            AccountConsumeCodexRateLimitResetCredit => "account/consumeCodexRateLimitResetCredit" {
                params: AccountConsumeCodexRateLimitResetCreditParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Account),
                origins: [Local, Ssh, Relay],
            },
            /// Recompute section `providerSetup` (today's `getProviderSetup` options); the section carries the result.
            AccountRefreshProviderSetup => "account/refreshProviderSetup" {
                params: AccountRefreshProviderSetupParams,
                result: v2::feed::EmptyResult,
                scope: none,
                class: C2,
                mutation: op(Account),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session read action `searchLocalProviderModels`.
            LocalProviderSearchLocalProviderModels => "localProvider/searchLocalProviderModels" {
                params: LocalProviderSearchLocalProviderModelsParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh],
            },
            /// Today's session read action `inspectHuggingFaceModel`.
            LocalProviderInspectHuggingFaceModel => "localProvider/inspectHuggingFaceModel" {
                params: LocalProviderInspectHuggingFaceModelParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh],
            },
            /// Today's session read action `getLocalProviderModelDetails`.
            LocalProviderGetLocalProviderModelDetails => "localProvider/getLocalProviderModelDetails" {
                params: LocalProviderGetLocalProviderModelDetailsParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `installLocalProviderModel`.
            LocalProviderInstallLocalProviderModel => "localProvider/installLocalProviderModel" {
                params: LocalProviderInstallLocalProviderModelParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(LocalProvider),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `startLocalProviderInstallation`.
            LocalProviderStartLocalProviderInstallation => "localProvider/startLocalProviderInstallation" {
                params: LocalProviderStartLocalProviderInstallationParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(LocalProvider),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `cancelLocalProviderInstallation`.
            LocalProviderCancelLocalProviderInstallation => "localProvider/cancelLocalProviderInstallation" {
                params: LocalProviderCancelLocalProviderInstallationParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(LocalProvider),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `discardLocalProviderInstallation`.
            LocalProviderDiscardLocalProviderInstallation => "localProvider/discardLocalProviderInstallation" {
                params: LocalProviderDiscardLocalProviderInstallationParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(LocalProvider),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `setLocalProviderIdleTtl`.
            LocalProviderSetLocalProviderIdleTtl => "localProvider/setLocalProviderIdleTtl" {
                params: LocalProviderSetLocalProviderIdleTtlParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(LocalProvider),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `setLocalProviderContext`.
            LocalProviderSetLocalProviderContext => "localProvider/setLocalProviderContext" {
                params: LocalProviderSetLocalProviderContextParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(LocalProvider),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `registerHuggingFaceModel`.
            LocalProviderRegisterHuggingFaceModel => "localProvider/registerHuggingFaceModel" {
                params: LocalProviderRegisterHuggingFaceModelParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(LocalProvider),
                origins: [Local, Ssh],
            },
            /// Today's session configure action `startLocalProviderModelMaintenance`.
            LocalProviderStartLocalProviderModelMaintenance => "localProvider/startLocalProviderModelMaintenance" {
                params: LocalProviderStartLocalProviderModelMaintenanceParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(LocalProvider),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `deleteLocalProviderModel`.
            LocalProviderDeleteLocalProviderModel => "localProvider/deleteLocalProviderModel" {
                params: LocalProviderDeleteLocalProviderModelParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(LocalProvider),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session read action `getUsageDashboard`.
            UsageGetUsageDashboard => "usage/getUsageDashboard" {
                params: UsageGetUsageDashboardParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Today's session read action `getUsageStats`.
            UsageGetUsageStats => "usage/getUsageStats" {
                params: UsageGetUsageStatsParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Today's session read action `getUsageRequests`.
            UsageGetUsageRequests => "usage/getUsageRequests" {
                params: UsageGetUsageRequestsParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Today's session read action `getUpdateStatus`.
            UpdateGetUpdateStatus => "update/getUpdateStatus" {
                params: UpdateGetUpdateStatusParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `checkForUpdate`.
            UpdateCheckForUpdate => "update/checkForUpdate" {
                params: UpdateCheckForUpdateParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Update),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `runUpdateNow`.
            UpdateRunUpdateNow => "update/runUpdateNow" {
                params: UpdateRunUpdateNowParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Update),
                origins: [Local, Ssh, Relay],
            },
            /// Desktop updater check/install from any client; the core forwards `host/update/command`.
            UpdateDesktopCommand => "update/desktop/command" {
                params: v2::host::UpdateDesktopCommandParams,
                result: JsonValue,
                scope: global("update"),
                class: C2,
                mutation: op(Update),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session read action `getVoiceStatus`.
            VoiceGetVoiceStatus => "voice/getVoiceStatus" {
                params: VoiceGetVoiceStatusParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `toggleVoice`.
            VoiceToggleVoice => "voice/toggleVoice" {
                params: VoiceToggleVoiceParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Voice),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `transcribeAudio`.
            VoiceTranscribeAudio => "voice/transcribeAudio" {
                params: VoiceTranscribeAudioParams,
                result: JsonValue,
                scope: thread_or_global(thread_id, "voice"),
                class: C2,
                mutation: op(Voice),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `prepareTranscription`.
            VoicePrepareTranscription => "voice/prepareTranscription" {
                params: VoicePrepareTranscriptionParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Voice),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session read action `getTidyEngineStatus`.
            TidyGetTidyEngineStatus => "tidy/getTidyEngineStatus" {
                params: TidyGetTidyEngineStatusParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Today's session read action `getTidyInstallStatus`.
            TidyGetTidyInstallStatus => "tidy/getTidyInstallStatus" {
                params: TidyGetTidyInstallStatusParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Today's session read action `skillsStatus`.
            SkillsSkillsStatus => "skills/skillsStatus" {
                params: SkillsSkillsStatusParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Today's session read action `skillContent`.
            SkillsSkillContent => "skills/skillContent" {
                params: SkillsSkillContentParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Today's session read action `getDisabledSkills`.
            SkillsGetDisabledSkills => "skills/getDisabledSkills" {
                params: SkillsGetDisabledSkillsParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `addSkill`.
            SkillsAddSkill => "skills/addSkill" {
                params: SkillsAddSkillParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Skills),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `saveSkill`.
            SkillsSaveSkill => "skills/saveSkill" {
                params: SkillsSaveSkillParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Skills),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `removeSkill`.
            SkillsRemoveSkill => "skills/removeSkill" {
                params: SkillsRemoveSkillParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Skills),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `reloadSkills`.
            SkillsReloadSkills => "skills/reloadSkills" {
                params: SkillsReloadSkillsParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Skills),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `setDisabledSkills`.
            SkillsSetDisabledSkills => "skills/setDisabledSkills" {
                params: SkillsSetDisabledSkillsParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Skills),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `setSkillEnabled`: switches one status row's skill in the stored disabled list.
            SkillsSetSkillEnabled => "skills/setSkillEnabled" {
                params: SkillsSetSkillEnabledParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Skills),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session read action `pluginsStatus`.
            PluginsPluginsStatus => "plugins/pluginsStatus" {
                params: PluginsPluginsStatusParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `addPlugin`.
            PluginsAddPlugin => "plugins/addPlugin" {
                params: PluginsAddPluginParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Plugins),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `updatePlugin`.
            PluginsUpdatePlugin => "plugins/updatePlugin" {
                params: PluginsUpdatePluginParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Plugins),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `setPluginEnabled`.
            PluginsSetPluginEnabled => "plugins/setPluginEnabled" {
                params: PluginsSetPluginEnabledParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Plugins),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `removePlugin`.
            PluginsRemovePlugin => "plugins/removePlugin" {
                params: PluginsRemovePluginParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Plugins),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `reloadPlugins`.
            PluginsReloadPlugins => "plugins/reloadPlugins" {
                params: PluginsReloadPluginsParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Plugins),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session read action `toolsStatus`.
            ToolsToolsStatus => "tools/toolsStatus" {
                params: ToolsToolsStatusParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `memoryControl`.
            MemoryMemoryControl => "memory/memoryControl" {
                params: MemoryMemoryControlParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Memory),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `recall`.
            MemoryRecall => "memory/recall" {
                params: MemoryRecallParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Memory),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `runDoctor`.
            DiagnosticsRunDoctor => "diagnostics/runDoctor" {
                params: DiagnosticsRunDoctorParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Diagnostics),
                origins: [Local, Ssh, Relay],
            },
        } $rest);
    };
}

pub(super) use rows;
