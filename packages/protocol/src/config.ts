// Generated from the Rust crates easyhub-protocol and easyhub-app-protocol
// (cargo test -p easyhub-app-protocol with EASYHUB_UPDATE_PROTOCOL_GOLDEN=1). Do not edit.

import type { LocalProviderModule } from "./account.ts";
import type { AutoEffortBase, AutoEffortModule, EnabledModule, InstallableModule, InstructionFilesMode, JsonValue, LoginFlowId, MemoryModule, OpId, ThreadId } from "./common.ts";
import type { GitModule } from "./git.ts";

/**
 * The one bot order (Lead and Sessions bot lists): trimmed, de-duplicated agent ids, at most
 * 500. Mixy is pinned first by the UI and is not part of it. Empty means no stored order.
 * Result of `config/getBotOrder` and `config/setBotOrder`.
 */
export type BotOrder = { order: Array<string>, };

/**
 * Channel-bridge tool call (today's channel `POST /call`).
 */
export type ChannelCallParams = {
/**
 * Today's `callId`.
 */
opId: OpId, name: string, args: JsonValue, };

/**
 * Params of `channel/deleteSchedule`.
 */
export type ChannelDeleteScheduleParams = { opId: OpId, threadId?: ThreadId, name: string, };

/**
 * Params of `channel/deleteWebhook`.
 */
export type ChannelDeleteWebhookParams = { opId: OpId, threadId?: ThreadId, name: string, };

/**
 * Params of `channel/getChannelSettings`.
 */
export type ChannelGetChannelSettingsParams = { threadId?: ThreadId, options?: JsonValue, };

/**
 * Params of `channel/getChannelSetup`.
 */
export type ChannelGetChannelSetupParams = { threadId?: ThreadId, };

/**
 * Params of `channel/getChannelWorkerStatus`.
 */
export type ChannelGetChannelWorkerStatusParams = { threadId?: ThreadId, };

/**
 * Params of `channel/retryRoutineDelivery`.
 */
export type ChannelRetryRoutineDeliveryParams = { opId: OpId, threadId?: ThreadId, kind: string, name: string, };

/**
 * Params of `channel/runScheduleNow`.
 */
export type ChannelRunScheduleNowParams = { opId: OpId, threadId?: ThreadId, name: string, };

/**
 * Params of `channel/runWebhookNow`.
 */
export type ChannelRunWebhookNowParams = { opId: OpId, threadId?: ThreadId, name: string, };

/**
 * Params of `channel/saveSchedule`.
 */
export type ChannelSaveScheduleParams = { opId: OpId, threadId?: ThreadId, entry: JsonValue, };

/**
 * Params of `channel/saveWebhook`.
 */
export type ChannelSaveWebhookParams = { opId: OpId, threadId?: ThreadId, entry: JsonValue, };

/**
 * Params of `channel/setScheduleEnabled`.
 */
export type ChannelSetScheduleEnabledParams = { opId: OpId, threadId?: ThreadId, name: string, enabled: boolean, };

/**
 * Params of `channel/setWebhookConfig`.
 */
export type ChannelSetWebhookConfigParams = { opId: OpId, threadId?: ThreadId, patch: JsonValue, };

/**
 * Params of `channel/setWebhookEnabled`.
 */
export type ChannelSetWebhookEnabledParams = { opId: OpId, threadId?: ThreadId, name: string, enabled: boolean, };

/**
 * Params of `channel/testWebhook`.
 */
export type ChannelTestWebhookParams = { opId: OpId, threadId?: ThreadId, name: string, };

export type ConfigBatchWriteParams = { opId: OpId, edits: Array<ConfigEdit>, };

/**
 * Params of `config/claimSetupRequest`.
 */
export type ConfigClaimSetupRequestParams = { opId: OpId, threadId?: ThreadId, id: string, owner: string, };

/**
 * Params of `config/completeOnboarding`.
 */
export type ConfigCompleteOnboardingParams = { opId: OpId, threadId?: ThreadId, payload?: JsonValue, };

/**
 * Params of `config/completeSetupRequest`.
 */
export type ConfigCompleteSetupRequestParams = { opId: OpId, threadId?: ThreadId, id: string, owner: string, receipt: JsonValue, };

/**
 * Params of `config/createWorkflow`.
 */
export type ConfigCreateWorkflowParams = { opId: OpId, threadId?: ThreadId, payload: JsonValue, };

/**
 * Params of `config/deleteWorkflow`.
 */
export type ConfigDeleteWorkflowParams = { opId: OpId, threadId?: ThreadId, workflowId: string, };

export type ConfigEdit = { path: ConfigPath, value: JsonValue, mode?: ConfigWriteMode, };

/**
 * Params of `config/getAutoClear`.
 */
export type ConfigGetAutoClearParams = { threadId?: ThreadId, };

/**
 * Params of `config/getBotOrder`.
 */
export type ConfigGetBotOrderParams = { threadId?: ThreadId, };

/**
 * Params of `config/getCacheWarmingSettings`.
 */
export type ConfigGetCacheWarmingSettingsParams = { threadId?: ThreadId, };

/**
 * Params of `config/getCompactionSettings`.
 */
export type ConfigGetCompactionSettingsParams = { threadId?: ThreadId, };

/**
 * Params of `config/getConfiguredOrchestrationMode`.
 */
export type ConfigGetConfiguredOrchestrationModeParams = { threadId?: ThreadId, };

/**
 * Params of `config/getDeveloperSettings`.
 */
export type ConfigGetDeveloperSettingsParams = { threadId?: ThreadId, };

/**
 * Params of `config/getHeartbeatSettings`.
 */
export type ConfigGetHeartbeatSettingsParams = { threadId?: ThreadId, };

/**
 * Params of `config/getNetworkProxy`.
 */
export type ConfigGetNetworkProxyParams = { threadId?: ThreadId, options?: JsonValue, };

/**
 * Params of `config/getOrchestrationMode`.
 */
export type ConfigGetOrchestrationModeParams = { threadId?: ThreadId, };

/**
 * Params of `config/getOutputStyle`.
 */
export type ConfigGetOutputStyleParams = { threadId?: ThreadId, };

/**
 * Params of `config/getProfile`.
 */
export type ConfigGetProfileParams = { threadId?: ThreadId, };

/**
 * Params of `config/getReactionSettings`.
 */
export type ConfigGetReactionSettingsParams = { threadId?: ThreadId, };

/**
 * Params of `config/getRecapSettings`.
 */
export type ConfigGetRecapSettingsParams = { threadId?: ThreadId, };

/**
 * Params of `config/getSessionTitleSettings`.
 */
export type ConfigGetSessionTitleSettingsParams = { threadId?: ThreadId, };

/**
 * Params of `config/getSettingsSnapshot`: `options` is `{ heavy }` (default on: adds the MCP, plugin and skill status).
 */
export type ConfigGetSettingsSnapshotParams = { threadId?: ThreadId, options?: JsonValue, };

/**
 * Params of `config/getSystemShell`.
 */
export type ConfigGetSystemShellParams = { threadId?: ThreadId, };

/**
 * Params of `config/getTheme`.
 */
export type ConfigGetThemeParams = { threadId?: ThreadId, };

/**
 * Params of `config/getToolModuleSettings`.
 */
export type ConfigGetToolModuleSettingsParams = { threadId?: ThreadId, };

/**
 * Params of `config/getUpdateSettings`.
 */
export type ConfigGetUpdateSettingsParams = { threadId?: ThreadId, };

/**
 * Params of `config/getWorkflowPack`.
 */
export type ConfigGetWorkflowPackParams = { threadId?: ThreadId, workflowId: string, };

/**
 * Params of `config/getWorktreeSettings`.
 */
export type ConfigGetWorktreeSettingsParams = { threadId?: ThreadId, };

/**
 * Params of `config/installBuiltinFeature`.
 */
export type ConfigInstallBuiltinFeatureParams = { opId: OpId, threadId?: ThreadId, name: string, options?: JsonValue, };

/**
 * Params of `config/isSetupRequestActive`.
 */
export type ConfigIsSetupRequestActiveParams = { threadId?: ThreadId, id: string, owner: string, };

/**
 * Params of `config/listOutputStyles`.
 */
export type ConfigListOutputStylesParams = { threadId?: ThreadId, };

export type ConfigPath = string;

export type ConfigReadParams = { keys?: Array<ConfigPath>, };

export type ConfigReadResponse = { config: JsonValue, };

/**
 * Params of `config/saveStarterGuideState`.
 */
export type ConfigSaveStarterGuideStateParams = { opId: OpId, threadId?: ThreadId, state: JsonValue, };

/**
 * Params of `config/saveWorkflowPack`.
 */
export type ConfigSaveWorkflowPackParams = { opId: OpId, threadId?: ThreadId, payload: JsonValue, };

/**
 * Params of `config/setAiSessionTitles`.
 */
export type ConfigSetAiSessionTitlesParams = { opId: OpId, threadId?: ThreadId, enabled: boolean, };

/**
 * Params of `config/setAutoClear`.
 */
export type ConfigSetAutoClearParams = { opId: OpId, threadId?: ThreadId, input?: JsonValue, };

/**
 * Params of `config/setAutoEffortBase`.
 */
export type ConfigSetAutoEffortBaseParams = { opId: OpId, threadId?: ThreadId, level: string, };

/**
 * Params of `config/setAutoUpdate`.
 */
export type ConfigSetAutoUpdateParams = { opId: OpId, threadId?: ThreadId, enabled: boolean, };

/**
 * Params of `config/setBotOrder`. Node rejects more than 500 ids, or an id that is empty after
 * trimming or longer than 128, with `usage: setBotOrder(an array of agent ids)`; an empty
 * list clears the stored order.
 */
export type ConfigSetBotOrderParams = { opId: OpId, threadId?: ThreadId, order: Array<string>, };

/**
 * Params of `config/setBuiltinToolEnabled`.
 */
export type ConfigSetBuiltinToolEnabledParams = { opId: OpId, threadId?: ThreadId, name: string, enabled: boolean, };

/**
 * Params of `config/setCacheWarmingEnabled`.
 */
export type ConfigSetCacheWarmingEnabledParams = { opId: OpId, threadId?: ThreadId, enabled: boolean, };

/**
 * Params of `config/setCompactionSettings`.
 */
export type ConfigSetCompactionSettingsParams = { opId: OpId, threadId?: ThreadId, input?: JsonValue, };

/**
 * Params of `config/setDeveloperOption`.
 */
export type ConfigSetDeveloperOptionParams = { opId: OpId, threadId?: ThreadId, id: string, enabled: boolean, };

/**
 * Params of `config/setExtensionScope`.
 */
export type ConfigSetExtensionScopeParams = { opId: OpId, threadId?: ThreadId, kind: string, name: string, projects?: Array<string>, };

/**
 * Params of `config/setHeartbeatEnabled`.
 */
export type ConfigSetHeartbeatEnabledParams = { opId: OpId, threadId?: ThreadId, enabled: boolean, };

/**
 * Params of `config/setHeartbeatInterval`.
 */
export type ConfigSetHeartbeatIntervalParams = { opId: OpId, threadId?: ThreadId, minutes: number, };

/**
 * Params of `config/setMemoryToolsEnabled`.
 */
export type ConfigSetMemoryToolsEnabledParams = { opId: OpId, threadId?: ThreadId, enabled: boolean, };

/**
 * Params of `config/setModelPreferences`.
 */
export type ConfigSetModelPreferencesParams = { opId: OpId, threadId?: ThreadId, providerId: string, changes: JsonValue, };

/**
 * Params of `config/setNetworkProxy`.
 */
export type ConfigSetNetworkProxyParams = { opId: OpId, threadId?: ThreadId, patch: JsonValue, options?: JsonValue, };

/**
 * Params of `config/setProfile`.
 */
export type ConfigSetProfileParams = { opId: OpId, threadId?: ThreadId, input?: JsonValue, };

/**
 * Params of `config/setReactionsEnabled`.
 */
export type ConfigSetReactionsEnabledParams = { opId: OpId, threadId?: ThreadId, enabled: boolean, };

/**
 * Params of `config/setRecapEnabled`.
 */
export type ConfigSetRecapEnabledParams = { opId: OpId, threadId?: ThreadId, enabled: boolean, };

/**
 * Params of `config/setSystemShell`.
 */
export type ConfigSetSystemShellParams = { opId: OpId, threadId?: ThreadId, input: JsonValue, };

/**
 * Params of `config/setTheme`.
 */
export type ConfigSetThemeParams = { opId: OpId, threadId?: ThreadId, id: string, options?: JsonValue, };

/**
 * Params of `config/setWebSearchEnabled`.
 */
export type ConfigSetWebSearchEnabledParams = { opId: OpId, threadId?: ThreadId, enabled: boolean, };

/**
 * Params of `config/setWebSearchRoute`.
 */
export type ConfigSetWebSearchRouteParams = { opId: OpId, threadId?: ThreadId, next: JsonValue, };

/**
 * Params of `config/setWorktreeSettings`.
 */
export type ConfigSetWorktreeSettingsParams = { opId: OpId, threadId?: ThreadId, patch: JsonValue, };

/**
 * Params of `config/skipOnboarding`.
 */
export type ConfigSkipOnboardingParams = { opId: OpId, threadId?: ThreadId, };

/**
 * Params of `config/testNetworkProxy`.
 */
export type ConfigTestNetworkProxyParams = { threadId?: ThreadId, options?: JsonValue, };

export type ConfigValueWriteParams = { opId: OpId,
/**
 * The scope the writer announces once the write is saved (Node's `notifySettingsChanged(scope)` after
 * `updateSetting`, remote-methods.ts:1098): `ui/settings/changed` is published even when the write changed nothing,
 * before the `agent` change the write itself makes.
 */
announce?: SettingsScope, path: ConfigPath, value: JsonValue, mode?: ConfigWriteMode, };

/**
 * How a `config/value/write` edit applies.
 */
export type ConfigWriteMode = "replace" | "initializeIfMissing" | "mergePatch" | "mergePatchBots" | "setConversation";

/**
 * The stored value after the write (`initializeIfMissing` returns the kept value), and the `agent` and `desktop`
 * subtrees of the config that same locked update saved (what Node's `updateConfigAsync` returned to the desktop).
 */
export type ConfigWriteResponse = { revision: number, values: Array<JsonValue>, config: JsonValue, };

/**
 * Params of `diagnostics/runDoctor`.
 */
export type DiagnosticsRunDoctorParams = { opId: OpId, threadId?: ThreadId, options?: JsonValue, };

/**
 * Params of `import/cancelConversationImport`.
 */
export type ImportCancelConversationImportParams = { opId: OpId, threadId?: ThreadId, params: JsonValue, };

/**
 * Params of `import/getConversationImportJobs`.
 */
export type ImportGetConversationImportJobsParams = { threadId?: ThreadId, params?: JsonValue, };

/**
 * Params of `import/listImportableConversations`.
 */
export type ImportListImportableConversationsParams = { threadId?: ThreadId, params: JsonValue, };

/**
 * The job snapshot exactly as `import/getConversationImportJobs` lists it (`jobId`, `seq`, `state`, `processed`, ...).
 */
export type ImportProgressUpdatedParams = { job: JsonValue, };

/**
 * Params of `import/registerConversationImportFile`.
 */
export type ImportRegisterConversationImportFileParams = { opId: OpId, threadId?: ThreadId, params: JsonValue, };

/**
 * Params of `import/startConversationImport`.
 */
export type ImportStartConversationImportParams = { opId: OpId, threadId?: ThreadId, params: JsonValue, };

/**
 * Params of `mcp/addMcpServer`.
 */
export type McpAddMcpServerParams = { opId: OpId, threadId?: ThreadId, input: JsonValue, };

/**
 * Params of `mcp/beginMcpOAuthLogin`.
 */
export type McpBeginMcpOAuthLoginParams = { opId: OpId, threadId?: ThreadId, name: string, options?: JsonValue, };

/**
 * Params of `mcp/cancelMcpOAuthLogin`.
 */
export type McpCancelMcpOAuthLoginParams = { opId: OpId, threadId?: ThreadId, flowId: LoginFlowId, };

/**
 * Params of `mcp/completeMcpOAuthLogin`.
 */
export type McpCompleteMcpOAuthLoginParams = { opId: OpId, threadId?: ThreadId, flowId: LoginFlowId, callbackUrl: string, };

/**
 * Params of `mcp/enablePluginMcp`.
 */
export type McpEnablePluginMcpParams = { opId: OpId, threadId?: ThreadId, plugin: JsonValue, };

/**
 * Params of `mcp/getMcpOAuthLoginStatus`.
 */
export type McpGetMcpOAuthLoginStatusParams = { threadId?: ThreadId, flowId: LoginFlowId, options?: JsonValue, };

/**
 * Params of `mcp/getMcpServerConfig`.
 */
export type McpGetMcpServerConfigParams = { threadId?: ThreadId, name: string, };

/**
 * Params of `mcp/mcpStatus`.
 */
export type McpMcpStatusParams = { threadId?: ThreadId, };

/**
 * Params of `mcp/probeMcpServerAuth`.
 */
export type McpProbeMcpServerAuthParams = { opId: OpId, threadId?: ThreadId, cfg: JsonValue, };

/**
 * Params of `mcp/reconnectMcp`.
 */
export type McpReconnectMcpParams = { opId: OpId, threadId?: ThreadId, name?: string, };

/**
 * Params of `mcp/removeMcpServer`.
 */
export type McpRemoveMcpServerParams = { opId: OpId, threadId?: ThreadId, name: string, };

/**
 * Params of `mcp/saveMcpServer`.
 */
export type McpSaveMcpServerParams = { opId: OpId, threadId?: ThreadId, input: JsonValue, };

/**
 * Params of `mcp/setMcpServerEnabled`.
 */
export type McpSetMcpServerEnabledParams = { opId: OpId, threadId?: ThreadId, name: string, enabled: boolean, };

/**
 * Params of `mcp/signOutMcpServer`.
 */
export type McpSignOutMcpServerParams = { opId: OpId, threadId?: ThreadId, name: string, };

/**
 * Params of `memory/memoryControl`.
 */
export type MemoryMemoryControlParams = { opId: OpId, threadId?: ThreadId, args?: JsonValue, };

/**
 * Params of `memory/recall`.
 */
export type MemoryRecallParams = { opId: OpId, threadId?: ThreadId, query: string, args?: JsonValue, };

/**
 * Params of `plugins/addPlugin`.
 */
export type PluginsAddPluginParams = { opId: OpId, threadId?: ThreadId, source: JsonValue, };

/**
 * Params of `plugins/pluginsStatus`.
 */
export type PluginsPluginsStatusParams = { threadId?: ThreadId, };

/**
 * Params of `plugins/reloadPlugins`.
 */
export type PluginsReloadPluginsParams = { opId: OpId, threadId?: ThreadId, };

/**
 * Params of `plugins/removePlugin`.
 */
export type PluginsRemovePluginParams = { opId: OpId, threadId?: ThreadId, plugin: JsonValue, };

/**
 * Params of `plugins/setPluginEnabled`.
 */
export type PluginsSetPluginEnabledParams = { opId: OpId, threadId?: ThreadId, plugin: JsonValue, enabled: boolean, };

/**
 * Params of `plugins/updatePlugin`.
 */
export type PluginsUpdatePluginParams = { opId: OpId, threadId?: ThreadId, plugin: JsonValue, };

/**
 * Node's `SettingsChange.scope` (shared/settings-changed.ts `SETTINGS_SCOPES`).
 */
export type SettingsScope = "desktop" | "git" | "permissions" | "notifications" | "agent";

/**
 * Params of `skills/addSkill`.
 */
export type SkillsAddSkillParams = { opId: OpId, threadId?: ThreadId, input: JsonValue, };

/**
 * Params of `skills/getDisabledSkills`.
 */
export type SkillsGetDisabledSkillsParams = { threadId?: ThreadId, };

/**
 * Params of `skills/reloadSkills`.
 */
export type SkillsReloadSkillsParams = { opId: OpId, threadId?: ThreadId, };

/**
 * Params of `skills/removeSkill`.
 */
export type SkillsRemoveSkillParams = { opId: OpId, threadId?: ThreadId, input: JsonValue, };

/**
 * Params of `skills/saveSkill`.
 */
export type SkillsSaveSkillParams = { opId: OpId, threadId?: ThreadId, input: JsonValue, };

/**
 * Params of `skills/setDisabledSkills`.
 */
export type SkillsSetDisabledSkillsParams = { opId: OpId, threadId?: ThreadId, names: Array<string>, };

/**
 * Params of `skills/setSkillEnabled`.
 */
export type SkillsSetSkillEnabledParams = { opId: OpId, threadId?: ThreadId,
/**
 * A `skillsStatus` row's `key` (`<sourceKey>:<name>`, e.g. `plugin:acme:setup`): that source's skill alone is switched.
 */
key: string, enabled: boolean, };

/**
 * Params of `skills/skillContent`.
 */
export type SkillsSkillContentParams = { threadId?: ThreadId,
/**
 * A skill name, or a `skillsStatus` row's `key` (`<sourceKey>:<name>`, e.g. `plugin:acme:setup`) for that source's skill.
 */
name: string, };

/**
 * Params of `skills/skillsStatus`.
 */
export type SkillsSkillsStatusParams = { threadId?: ThreadId, options?: JsonValue, };

/**
 * Params of `tidy/getTidyEngineStatus`.
 */
export type TidyGetTidyEngineStatusParams = { threadId?: ThreadId, };

/**
 * Params of `tidy/getTidyInstallStatus`.
 */
export type TidyGetTidyInstallStatusParams = { threadId?: ThreadId, };

/**
 * Value of the `toolModules` section.
 */
export type ToolModuleSettings = { instructionFiles: InstructionFilesMode, autoEffortBase: AutoEffortBase, webSearch: EnabledModule, memory: MemoryModule, git: GitModule, office: InstallableModule, tidy: InstallableModule, visualize: InstallableModule, media: InstallableModule, localProvider: LocalProviderModule, autoEffort: AutoEffortModule, };

/**
 * Params of `tools/toolsStatus`.
 */
export type ToolsToolsStatusParams = { threadId?: ThreadId, query?: string,
/**
 * `true`: the reply also carries `requestSnapshot`, the provider request the thread's next send
 * would carry (needs `threadId`).
 */
snapshot?: boolean,
/**
 * With snapshot: the user message the snapshot's request carries as its last turn, as the send of that message would;
 * a thread with no user turn yet cannot be encoded by every provider (Gemini refuses a request with nothing to send).
 */
snapshotUserMessage?: string, };

/**
 * `ui/providerModels/changed` (app feed) and `ui/providerModels/announce`: Node's `provider-models-changed` desktop
 * event `{origin}` (ipc-state-bridge.ts:113, remote-relay-push-lanes.ts:53).
 */
export type UiProviderModelsChangedParams = { origin: string, };

/**
 * `ui/settings/changed` (app feed) and `ui/settings/announce`: Node's `settings-changed` desktop event, which reached
 * the windows and every paired device (ipc-state-bridge.ts:114, remote-relay-push-lanes.ts:54).
 */
export type UiSettingsChangedParams = { scope: SettingsScope, };
