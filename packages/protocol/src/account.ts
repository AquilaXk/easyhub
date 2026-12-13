// Generated from the Rust crates easyhub-protocol and easyhub-app-protocol
// (cargo test -p easyhub-app-protocol with EASYHUB_UPDATE_PROTOCOL_GOLDEN=1). Do not edit.

import type { JsonValue, LocalDisk, LocalGpu, LocalHardware, LocalInstallation, LocalModel, LocalRuntime, LocalServerExit, LoginFlowId, OpId, ThreadId } from "./common.ts";

/**
 * Params of `account/authenticateProvider`.
 */
export type AccountAuthenticateProviderParams = { opId: OpId, threadId?: ThreadId, providerId: string, secret: string, };

/**
 * Params of `account/beginOAuthProviderLogin`.
 */
export type AccountBeginOAuthProviderLoginParams = { opId: OpId, threadId?: ThreadId, providerId: string, options?: JsonValue, };

/**
 * Params of `account/cancelOAuthProviderLogin`.
 */
export type AccountCancelOAuthProviderLoginParams = { opId: OpId, threadId?: ThreadId, flowId: LoginFlowId, };

/**
 * Params of `account/checkCustomProviderKeyEnv`.
 */
export type AccountCheckCustomProviderKeyEnvParams = { opId: OpId, threadId?: ThreadId, name: string, };

/**
 * Params of `account/completeOAuthProviderLogin`.
 */
export type AccountCompleteOAuthProviderLoginParams = { opId: OpId, threadId?: ThreadId, flowId: LoginFlowId, callbackUrl: string, };

/**
 * Params of `account/consumeCodexRateLimitResetCredit`.
 */
export type AccountConsumeCodexRateLimitResetCreditParams = { opId: OpId, threadId?: ThreadId, options?: JsonValue, };

/**
 * Params of `account/discoverCustomProviderModels`.
 */
export type AccountDiscoverCustomProviderModelsParams = { opId: OpId, threadId?: ThreadId, input: JsonValue, };

/**
 * Params of `account/forgetProviderAuth`.
 */
export type AccountForgetProviderAuthParams = { opId: OpId, threadId?: ThreadId, providerId: string, accountId?: string, };

/**
 * Params of `account/getOAuthProviderLoginStatus`.
 */
export type AccountGetOAuthProviderLoginStatusParams = { threadId?: ThreadId, flowId: LoginFlowId, };

/**
 * Params of `account/getQuotaHistory`.
 */
export type AccountGetQuotaHistoryParams = { threadId?: ThreadId, options?: JsonValue, };

/**
 * Params of `account/listWebSearchModels`.
 */
export type AccountListWebSearchModelsParams = { threadId?: ThreadId, options?: JsonValue, };

/**
 * Params of `account/loginOAuthProvider`.
 */
export type AccountLoginOAuthProviderParams = { opId: OpId, threadId?: ThreadId, providerId: string, };

/**
 * Params of `account/refreshProviderSetup`.
 */
export type AccountRefreshProviderSetupParams = { opId: OpId, force?: boolean, refresh?: boolean, unlockKeychain?: boolean, recheckKeychain?: boolean,
/**
 * A provider id whose current account's OAuth token is refreshed now unless it lasts
 * `minimumValidityMs` more (the host preflight of a benchmark run); needs `minimumValidityMs`.
 */
renewCredential?: string, minimumValidityMs?: number, };

/**
 * Params of `account/removeCustomProvider`.
 */
export type AccountRemoveCustomProviderParams = { opId: OpId, threadId?: ThreadId, providerId: string, };

/**
 * Params of `account/saveCustomProviderKey`.
 */
export type AccountSaveCustomProviderKeyParams = { opId: OpId, threadId?: ThreadId, providerId: string, secret: string, };

/**
 * Params of `account/saveCustomProvider`.
 */
export type AccountSaveCustomProviderParams = { opId: OpId, threadId?: ThreadId, input: JsonValue, };

/**
 * Params of `account/saveOpenAIUsageSessionKey`.
 */
export type AccountSaveOpenAIUsageSessionKeyParams = { opId: OpId, threadId?: ThreadId, secret: string, };

/**
 * Params of `account/saveProviderApiKey`.
 */
export type AccountSaveProviderApiKeyParams = { opId: OpId, threadId?: ThreadId, providerId: string, secret: string, options?: JsonValue, };

/**
 * Params of `account/testCustomProvider`.
 */
export type AccountTestCustomProviderParams = { opId: OpId, threadId?: ThreadId, input: JsonValue, };

/**
 * Params of `account/updateCustomProviderModel`.
 */
export type AccountUpdateCustomProviderModelParams = { opId: OpId, threadId?: ThreadId, providerId: string, modelId: string, patch: JsonValue, };

/**
 * Params of `account/updateProviderAccounts`.
 */
export type AccountUpdateProviderAccountsParams = { opId: OpId, threadId?: ThreadId, providerId: string, change: JsonValue, };

/**
 * Params of `localProvider/cancelLocalProviderInstallation`.
 */
export type LocalProviderCancelLocalProviderInstallationParams = { opId: OpId, threadId?: ThreadId, jobId: string, };

/**
 * Params of `localProvider/deleteLocalProviderModel`.
 */
export type LocalProviderDeleteLocalProviderModelParams = { opId: OpId, threadId?: ThreadId, confirmationToken: string, };

/**
 * Params of `localProvider/discardLocalProviderInstallation`.
 */
export type LocalProviderDiscardLocalProviderInstallationParams = { opId: OpId, threadId?: ThreadId, phase: string, modelId?: string, };

/**
 * Params of `localProvider/getLocalProviderModelDetails`.
 */
export type LocalProviderGetLocalProviderModelDetailsParams = { threadId?: ThreadId, modelId: string, };

/**
 * Params of `localProvider/inspectHuggingFaceModel`.
 */
export type LocalProviderInspectHuggingFaceModelParams = { threadId?: ThreadId, options: JsonValue, };

/**
 * Params of `localProvider/installLocalProviderModel`.
 */
export type LocalProviderInstallLocalProviderModelParams = { opId: OpId, threadId?: ThreadId, modelId: string, };

/**
 * The `localProvider` module: catalog status, server and queue status, installations and the
 * switches, flattened as Node merges them.
 */
export type LocalProviderModule = { platformSupported: boolean, available: boolean, runtime: LocalRuntime, hardware: LocalHardware, disk: LocalDisk, models: Array<LocalModel>, recommendation: LocalModel | null, running: boolean, starting: boolean, activeModel: string | null, gpu: LocalGpu | null, loadTimeMs: number | null, lastExit: LocalServerExit | null, lastError: string | null, activeRequests: number, queuedRequests: number, idleTtlSeconds: number,
/**
 * Epoch ms the idle server unloads, while armed.
 */
idleDeadline: number | null, lastUnloadError: string | null, installations: Array<LocalInstallation>,
/**
 * The last installation command's failure, until the next command.
 */
installationCommandError: string | null, enabled: boolean,
/**
 * The runtime is installed and the module is installed.
 */
installed: boolean, };

/**
 * Params of `localProvider/registerHuggingFaceModel`.
 */
export type LocalProviderRegisterHuggingFaceModelParams = { opId: OpId, threadId?: ThreadId, previewId: string, licenseAccepted: boolean, };

/**
 * Params of `localProvider/searchLocalProviderModels`.
 */
export type LocalProviderSearchLocalProviderModelsParams = { threadId?: ThreadId, query: string, };

/**
 * Params of `localProvider/setLocalProviderContext`.
 */
export type LocalProviderSetLocalProviderContextParams = { opId: OpId, threadId?: ThreadId, modelId: string,
/**
 * `null` is the automatic context size (the old main process accepted it: boundary/validate/capability_settings.rs
 * refuses only a size below 16384; boundary/validate/capability.rs still requires the field to be present).
 */
tokens: number | null, };

/**
 * Params of `localProvider/setLocalProviderIdleTtl`.
 */
export type LocalProviderSetLocalProviderIdleTtlParams = { opId: OpId, threadId?: ThreadId, seconds: number, };

/**
 * Params of `localProvider/startLocalProviderInstallation`.
 */
export type LocalProviderStartLocalProviderInstallationParams = { opId: OpId, threadId?: ThreadId, phase: string, modelId?: string, };

/**
 * Params of `localProvider/startLocalProviderModelMaintenance`.
 */
export type LocalProviderStartLocalProviderModelMaintenanceParams = { opId: OpId, threadId?: ThreadId, modelId: string, operation: string, };

export type ProxyAccountRouting = { provider: string, accountId: string, sessionAccountId: string | null, };

/**
 * The answer to a [`ProxyCall`].
 */
export type ProxyAnswer = { "result": "sent", attempts: number, } | { "result": "models", models: Array<ProxyModel>,
/**
 * Whether the PC has an authoritative listing, even when it is empty.
 */
complete?: boolean,
/**
 * Why `models` are not the PC's whole answer, as its latest listing stated it; `shouldRetry` is `false` when the PC
 * tells it (the user can act on it). Absent when they are, or when no cause is known.
 */
reason?: ProxyFailure, } | { "result": "usable", usable: boolean, } | { "result": "route", route: ProxyWireRoute | null, } | { "result": "providerConfig",
/**
 * In the order the PC advertised them: a JSON object on the wire, whose key order Node keeps
 * (the setup lists custom providers in it).
 */
providers: { [key in string]?: ProxyProviderInfo },
/**
 * Whether the PC's registry is loaded. An older PC omits it, and the server then reads the
 * answer as loaded only when it names an enabled provider.
 */
ready?: boolean, } | { "result": "failed", failure: ProxyFailure, };

/**
 * A file part's bytes. The sender's attachment-store reference means nothing on the PC, so it
 * is never carried: the sender inlines the bytes (under its byte budget), and a reference that
 * stays travels as `unavailable`.
 */
export type ProxyBinary = { "kind": "base64", data: string, } | { "kind": "unavailable" };

export type ProxyBudget = { transportMs: number, semanticMs: number, };

export type ProxyCacheTier = "tier3" | "env";

/**
 * What the remote runtime asks of the PC's providers (`ModelProxyProvider`,
 * `quota-reading.mjs:93`, `loadModelProxyProviderConfig`).
 */
export type ProxyCall = { "method": "send", provider: string, request: ProxyRequest, } | { "method": "sessionSend", provider: string, request: ProxyRequest, } | { "method": "listModels", provider: string, refresh: boolean, } | { "method": "quotaUsable", provider: string, model: string, } | { "method": "resolveWireRoute", provider: string, model: string, context: ProxyRouteContext, } | { "method": "providerConfig" };

/**
 * Why a session's transcript cannot be reused on the route asked (`cache_tail::Cold`).
 */
export type ProxyCold = "expired" | "unproven";

export type ProxyContent = string | Array<ProxyPart>;

/**
 * The input-cache counters of one response, absent kept apart from zero (`cache_tail::Counters`).
 */
export type ProxyCounters = { read: number | null, created: number | null, created5m: number | null, created1h: number | null, };

/**
 * A custom provider's reasoning wire contract (``CustomReasoning``).
 */
export type ProxyCustomReasoning = { wireFormat: string, wireValues: { [key in string]?: string }, replay: boolean, };

export type ProxyDelivery = "notSent" | "ambiguous" | "accepted";

export type ProxyDocument = { "kind": "base64", mediaType: string, data: string, } | { "kind": "text", mediaType: string | null, data: string, } | { "kind": "content", content: JsonValue, };

export type ProxyEffortProjection = { initialEffort: string,
/**
 * `(message index, effort)` pairs; a JSON object would key them by text.
 */
updates: Array<[number, string]>, };

export type ProxyErrorKind = "overloaded" | "rateLimited" | "quotaExhausted" | "entitlement" | "billing" | "auth" | "permission" | "contextOverflow" | "requestTooLarge" | "policy" | "serviceTierUnavailable" | "invalidRequest" | "imageRejected" | "replayRejected" | "toolSchemaRejected" | "transient" | "unknown";

/**
 * One stream event of an attempt (`StreamEvent`).
 */
export type ProxyEvent = { "type": "itemStart", item: ProxyItemKind, phase: ProxyPhase | null, } | { "type": "textDelta", text: string, } | { "type": "reasoningDelta", text: string, } | { "type": "progressDelta", text: string, } | { "type": "reasoningReplay", replay: ProxyReplay, } | { "type": "toolCallStart", id: string, name: string, } | { "type": "toolCallIdRenamed", from: string, to: string, } | { "type": "toolCallArgsDelta", id: string, delta: string, } | { "type": "toolCallDone", call: ProxyToolCall, } | { "type": "usage", usage: ProxyUsage, } | { "type": "refusal", text: string, } | { "type": "citation", value: JsonValue, } | { "type": "serverToolBlock", value: JsonValue, } | { "type": "providerKeepalive" } | { "type": "progress", kind: ProxyProgress, } | { "type": "chunkProgress", kind: ProxyProgress | null, } | { "type": "finalContent", text: string, } | { "type": "returnedCalls", calls: Array<ProxyToolCall>, } | { "type": "thinkingBlocks", value: JsonValue, } | { "type": "providerState", state: JsonValue, } | { "type": "notice", message: string, warn: boolean, } | { "type": "servedModel", model: string, } | { "type": "providerMetadata", value: JsonValue, } | { "type": "responseId", id: string, } | { "type": "accountRouting", provider: string, accountId: string, sessionAccountId: string | null, } | { "type": "accountSwitching", message: string, } | { "type": "accountChanged", provider: string, at: number, } | { "type": "toolExcluded", name: string, index: number, pointer: string, reason: string, message: string, } | { "type": "wireRerouted", route: JsonValue, } | { "type": "outputStarted" } | { "type": "contentSummary", has_thinking: boolean, block_types: Array<string>, } | { "type": "completed", stop: ProxyStop | null, pricingModel: string | null, requestMs: number | null, } | { "type": "attemptDiscarded" } | { "type": "attemptAbandoned", usage: ProxyUsage, model: string | null, } | { "type": "tailAsk", ask: number, route: string, manifest: ProxyManifest, } | { "type": "tailSettle", ask: number, counters: ProxyCounters | null, };

/**
 * A failed call as the sender's retry and recovery read it (the classified `ProviderError`);
 * credential-shaped text in the message is redacted and nothing else of the PC leaves it.
 */
export type ProxyFailure = { outcome: ProxyOutcome, kind: ProxyErrorKind, code: string | null, status: number | null, retryAfterMs: number | null, resetAtMs: number | null, quotaScope: ProxyQuotaScope | null, reauthRequired: boolean, shouldRetry: boolean | null, textEmitted: boolean, toolDispatched: boolean, toolInputCut: boolean, delivery: ProxyDelivery, transport: ProxyFault | null, message: string, partialUsage: ProxyUsage | null, partialModel: string | null, verificationUrl: string | null, rejectedTool: string | null, accountBlocked: boolean, unsafeToRetry: boolean, quotaLimit: string | null,
/**
 * The display-only notices the failed call raised before it failed (`ProviderError::notices`).
 */
notices: Array<ProxyNotice>, };

export type ProxyFault = { "fault": "connect", osCode: number | null, } | { "fault": "dns" } | { "fault": "reset" } | { "fault": "closed" } | { "fault": "tls" } | { "fault": "h2GoAway", code: number, } | { "fault": "h2RstStream", code: number, } | { "fault": "wsClose", code: number | null, } | { "fault": "keepaliveExpired", transport: ProxyTransportKind, } | { "fault": "truncatedStream" } | { "fault": "io", osCode: number | null, } | { "fault": "tooManyEncodings" } | { "fault": "corruptBody" };

export type ProxyHostedTool = { "kind": "webSearch", toolType: string, allowedDomains: Array<string>, userLocation: ProxyLocation | null, maxUses: number | null, contextSize: string | null, includeSources: boolean, };

export type ProxyImage = { "kind": "base64", data: string, mimeType: string, } | { "kind": "url", url: string, } | { "kind": "fileId", id: string, };

export type ProxyItemKind = "text" | "reasoning" | "tool";

export type ProxyLocation = { country: string | null, region: string | null, city: string | null, timezone: string | null, };

/**
 * The cache layout of the body a POST sends (`cache_tail::WireManifest`); digests are 64 lowercase hex digits.
 */
export type ProxyManifest = { markers: Array<ProxyMarker>,
/**
 * The prefix digest after each block, in wire order.
 */
boundaries: Array<string>,
/**
 * The index in `markers` of the marker that covers the session's transcript.
 */
tail: number | null, };

/**
 * One `cache_control` marker of the body a POST sends (`cache_tail::Marker`).
 */
export type ProxyMarker = { zone: ProxyZone, ttlMs: number,
/**
 * The ordinal of the marked block in wire order.
 */
block: number,
/**
 * The prefix digest through the marked block, 64 lowercase hex digits.
 */
digest: string, };

export type ProxyMessage = { role: ProxyRole, content: ProxyContent, cacheTier: ProxyCacheTier | null, toolCalls: Array<ProxyToolCall>, toolCallId: string | null, isError: boolean, phase: ProxyPhase | null, thinkingBlocks: JsonValue | null, assistantBlocks: JsonValue | null, nativeToolSearch: JsonValue | null, source: ProxyMessageSource | null, turnReminder: string | null, providerReplay: Array<ProxyReplay>,
/**
 * The account that served this answer, as the server kept it from the run's `accountRouting` event (Node
 * `providerMetadata.accountRouting`): the PC's pool reads it back from the history to keep the conversation on that account.
 */
accountRouting: ProxyAccountRouting | null,
/**
 * The user's words that open a turn. `source` then says `steering`, all a peer that predates this field reads: steering
 * keeps the words out of a tool result as well.
 */
prompt: boolean,
/**
 * The message a cut request ended with (`meta.sentRequestTail`): an Anthropic wire keeps what follows it out of it.
 * A peer that predates this field reads none.
 */
sentRequestTail: boolean,
/**
 * A person typed this message, as its submission recorded (`meta.transcript.typed`). A peer that predates this field
 * reads none.
 */
typed: boolean, };

export type ProxyMessageSource = "steering" | "streamCutRecovery" | "tailReminder";

/**
 * A model the PC's provider lists, with the first-response budget of its catalog entry.
 */
export type ProxyModel = { id: string, displayName: string | null,
/**
 * The row's own `name`, the label when no display name is known.
 */
name: string | null,
/**
 * A custom provider's own name for itself.
 */
providerName: string | null,
/**
 * A custom model added by hand.
 */
manual: boolean, supportsReasoningEffortUpdates: boolean | null, supportsPromptCaching: boolean | null, reasoningContentField: string | null, contextWindow: number | null,
/**
 * The largest window the listing states for the model.
 */
maxContextWindow: number | null,
/**
 * What a managed local runtime has allocated; bounds a selected window.
 */
runtimeContextWindow: number | null, maxOutputTokens: number | null,
/**
 * The row's own prices, USD per million tokens; absent when not finite.
 */
inputCostPerM: number | null, outputCostPerM: number | null, cacheReadCostPerM: number | null, cacheWriteCostPerM: number | null, supportsReasoning: boolean | null, reasoningLevels: Array<string>, defaultReasoningLevel: string | null, supportsImages: boolean | null, hidden: boolean, raw: JsonValue | null,
/**
 * The kind of model the listing states (`chat`, `embedding`, ...).
 */
mode: string | null,
/**
 * When the provider created the model (epoch seconds, as listed).
 */
created: number | null,
/**
 * The model a routing alias resolves to.
 */
aliasTarget: string | null,
/**
 * The wire id(s) the picker id is sent under.
 */
wire: string | { [level: string]: string } | null, picker: ProxyPicker, firstResponseBudget: ProxyBudget | null, };

/**
 * One display-only transcript notice (`StreamEvent::Notice`).
 */
export type ProxyNotice = { message: string, warn: boolean, };

/**
 * `RequestOptions` field for field. The connection scope and the model's output ceiling are the
 * PC's to derive, so they are not carried.
 */
export type ProxyOptions = { sessionId: string | null, effort: string | null, maxOutputTokensOverride: number | null, fast: boolean, toolChoice: string | null, verbosity: string | null, requestKind: string | null, iteration: number, promptCacheKey: string | null, promptCacheScope: string | null, xaiResponsesCacheScope: string | null, xaiApiMode?: string | null, xaiResponsesTransport?: string | null, modelParameters: JsonValue | null, thread: ProxyThread | null, parentSessionId: string | null, parallelToolCalls: boolean | null, temperature: number | null, effortProjection: ProxyEffortProjection | null, hostedTools: Array<ProxyHostedTool>, sharedCachePrefixCount: number | null, providerState: JsonValue | null,
/**
 * The server forked this request from a session (a side question) and gave it a transport scope of its own
 * (`options.transportScope`). Its string means nothing on this PC, which allocates a scope for the request and
 * releases it when the request ends.
 */
forkedTransportScope: boolean, };

/**
 * How the PC's broker ended a failed send.
 */
export type ProxyOutcome = { "outcome": "provider" } | { "outcome": "exhausted" } | { "outcome": "fallback", model: string, } | { "outcome": "admission" };

/**
 * A selectable non-effort, non-fast model parameter (``ParameterOption``).
 */
export type ProxyParameterOption = { id: string, label: string, kind: string, options: Array<ProxyParameterValue>, };

/**
 * One value of a picker parameter (``ParameterValue``).
 */
export type ProxyParameterValue = { value: string, label: string, contextWindow: number | null, };

export type ProxyPart = { "type": "text", text: string, cacheControl?: JsonValue, } | { "type": "image", source: ProxyImage, } | { "type": "file", source: ProxyBinary, mimeType: string, filename: string | null, } | { "type": "document", source: ProxyDocument, title: string | null, };

export type ProxyPhase = "commentary" | "finalAnswer";

/**
 * What the model picker shows beyond limits and capabilities (``PickerFields``).
 */
export type ProxyPicker = { releaseDate: string | null, accessPrograms: Array<string> | null, modelParameterOptions: Array<ProxyParameterOption>, parameterVariants: Array<{ [key in string]?: string }>, fastEfforts: Array<string>, serviceTiers: Array<ProxyServiceTier>, additionalSpeedTiers: Array<string>, reasoningOptions: Array<ProxyReasoningOption>, customReasoning: ProxyCustomReasoning | null, tier: string | null, latest: boolean, description: string | null, defaultServiceTier: string | null, defaultModelParameters: { [key in string]?: string }, defaultFast: boolean, supportsMaxMode: boolean, };

export type ProxyProgress = "semantic" | "reasoning" | "text" | "tool";

/**
 * What a server learns of one PC provider: usable or not, and its traits.
 */
export type ProxyProviderInfo = { enabled: boolean, type?: string, name?: string, hiddenModels?: Array<string>, authState?: string, modelProxy: ProxyTraits, };

export type ProxyQuotaScope = "minute" | "day" | "plan";

/**
 * A declared effort ladder (``ReasoningOption``).
 */
export type ProxyReasoningOption = { type: string, values: Array<string>, };

export type ProxyReplay = { owner: string, items: JsonValue, };

export type ProxyRequest = { model: string, messages: Array<ProxyMessage>, tools: Array<ProxyTool>, options: ProxyOptions, };

export type ProxyRole = "system" | "user" | "assistant" | "tool" | "developer";

export type ProxyRouteContext = {
/**
 * An agent/tool session, or a send carrying tools.
 */
agent: boolean,
/**
 * A session that predates the wire table (`model-proxy-provider.mjs:193`).
 */
legacy: boolean, };

export type ProxyRouteSource = "pinned" | "override" | "catalog" | "endpoints" | "family" | "default" | "legacy" | "unknown";

export type ProxyServiceTier = { id: string, name: string, description: string, };

export type ProxyStop = { "kind": "endTurn" } | { "kind": "toolUse" } | { "kind": "maxTokens" } | { "kind": "stopSequence" } | { "kind": "contentFilter" } | { "kind": "refusal" } | { "kind": "continueTurn" } | { "kind": "other", value: string, };

/**
 * Why the owner of a session's transcript refused a POST (`cache_tail::TailRefusal`): the PC does not send it.
 */
export type ProxyTailRefusal = { "refusal": "rebuild", ticket: number, cold: ProxyCold, } | { "refusal": "skip", cold: ProxyCold, } | { "refusal": "wait", ticket: number, } | { "refusal": "stale" };

export type ProxyThread = { id: string, window: number, turn: string | null, };

export type ProxyTool = { name: string, description: string, inputSchema: JsonValue, deferLoading: boolean, };

export type ProxyToolCall = { id: string, name: string, arguments: JsonValue, nativeType: string | null, };

/**
 * The adapter traits of a PC provider its stand-in needs.
 */
export type ProxyTraits = { inputExcludesCache?: boolean, nativePdf?: boolean, consumesReadWindows?: boolean, takesImages?: boolean, firstResponseBudget?: ProxyBudget, };

export type ProxyTransportKind = "http1" | "http2" | "webSocket";

export type ProxyUsage = { inputTokens: number, outputTokens: number, cacheReadTokens: number, cacheWriteTokens: number, cacheWrite1hTokens: number,
/**
 * Absent when the provider reported none; an explicit 0 stays 0.
 */
reasoningTokens: number | null,
/**
 * `reasoningTokensComplete === false` on an aggregate.
 */
reasoningIncomplete: boolean, raw: JsonValue | null, costTicks: number | null, };

/**
 * The owner's answer to one [`ProxyEvent::TailAsk`].
 */
export type ProxyVerdict = { "verdict": "send", generation: number, admittedAt: number, holdsMs: number | null, } | { "verdict": "refuse", refusal: ProxyTailRefusal, };

export type ProxyWire = "chat" | "responses" | "messages" | "gemini";

export type ProxyWireRoute = { wire: ProxyWire, source: ProxyRouteSource,
/**
 * `<provider>:<wire>`.
 */
profileId: string, };

/**
 * Where a cache marker sits on the wire (`cache_tail::Zone`).
 */
export type ProxyZone = "tools" | "system" | "messages";

/**
 * Params of `update/checkForUpdate`.
 */
export type UpdateCheckForUpdateParams = { opId: OpId, threadId?: ThreadId, options?: JsonValue, };

/**
 * Params of `update/getUpdateStatus`.
 */
export type UpdateGetUpdateStatusParams = { threadId?: ThreadId, };

/**
 * Params of `update/runUpdateNow`.
 */
export type UpdateRunUpdateNowParams = { opId: OpId, threadId?: ThreadId, };

/**
 * Params of `usage/getUsageDashboard`.
 */
export type UsageGetUsageDashboardParams = { threadId?: ThreadId, options?: JsonValue, };

/**
 * Params of `usage/getUsageRequests`.
 */
export type UsageGetUsageRequestsParams = { threadId?: ThreadId, options?: JsonValue, };

/**
 * Params of `usage/getUsageStats`.
 */
export type UsageGetUsageStatsParams = { threadId?: ThreadId, options?: JsonValue, };

/**
 * Params of `voice/getVoiceStatus`.
 */
export type VoiceGetVoiceStatusParams = { threadId?: ThreadId, };

/**
 * Params of `voice/prepareTranscription`.
 */
export type VoicePrepareTranscriptionParams = { opId: OpId, threadId?: ThreadId, };

/**
 * Params of `voice/toggleVoice`.
 */
export type VoiceToggleVoiceParams = { opId: OpId, threadId?: ThreadId, enabled: boolean, };

/**
 * Params of `voice/transcribeAudio`.
 */
export type VoiceTranscribeAudioParams = { opId: OpId, threadId?: ThreadId, input: JsonValue, };
