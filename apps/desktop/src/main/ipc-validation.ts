// The phone's page also loads this module for the capability request rules (remote-protocol-capabilities.ts), so it imports nothing
// from Node: what depends on the host's platform (whether a project path is absolute) is the caller's isAbsolutePath. The desktop's callers
// get the host's own check from ipc-capability-request.ts; the phone passes one that accepts either syntax.
// The source-control grammar is shared with the phone's protocol adapter (shared/scm-input.ts).
export {
  optionalGithubLoginOptions,
  requiredGitBranchName,
  requiredGitDiscardMode,
  requiredGitGlobalConfigKey,
  requiredGitLogLimit,
  requiredGitLogOffset,
  requiredGitLogQuery,
  requiredGitOptionalMessage,
  requiredGitPatch,
  requiredGitPath,
  requiredGitPaths,
  requiredGitRequestContextInput,
  requiredReviewDiffFiles,
  requiredString,
} from '../shared/scm-input';

export {
  requiredBrowserPermissionPolicy,
  requiredConversationNotificationSetting,
  requiredDesktopSettingKey,
  requiredNotificationDeviceId,
  requiredNotificationPreferencesPatch,
  requiredNotificationTarget,
  requiredNotificationVolume,
  requiredSessionRetentionSetting,
} from '../shared/settings-input';

export {
  type AbsolutePathCheck,
  CAPABILITY_ARITY,
  requiredCapabilityReadRequestsUsing,
  requiredCapabilityRequestUsing,
} from './ipc-validation/capability';

export {
  CUSTOM_MAX_API_KEY,
  CUSTOM_MAX_EXTRA_API_KEYS,
  CUSTOM_MAX_HEADERS,
  CUSTOM_MAX_MODEL_ID,
  CUSTOM_MAX_NAME,
  CUSTOM_MAX_OVERRIDES,
  CUSTOM_MAX_WIRE_VALUE,
  CUSTOM_REASONING_LEVELS,
  MODEL_PREFERENCE_CHANGES_MAX,
  requiredCustomModelPatch,
  requiredCustomProviderInput,
} from './ipc-validation/custom-provider';

export {
  requiredDesktopPetCommand,
  requiredDesktopPetComposer,
  requiredDesktopPetComposerRect,
  requiredDesktopPetDrag,
  requiredDesktopPetLayers,
  requiredDesktopPetNudge,
  requiredDesktopPetOption,
  requiredDesktopPetScale,
  requiredDesktopPetState,
  requiredDesktopPetText,
  requiredDesktopPetTheme,
} from './ipc-validation/desktop-pet';

export {
  attachmentImageBaseName,
  requiredAttachmentFile,
  requiredAttachmentImage,
  requiredExternalUrl,
  requiredModelCatalogOptions,
  requiredModelSelection,
  requiredSaveSource,
  requiredToolApprovalDecision,
  requiredZoomFactor,
  sanitizedFileName,
} from './ipc-validation/models-and-approvals';

export {
  projectDisplayName,
  requiredAbortOptions,
  requiredFileSearchLimit,
  requiredNewTaskDraft,
  requiredPromptContent,
  requiredSessionMessageCount,
  requiredSubmitOptions,
  requiredTranscriptHistoryRequest,
  requiredTranscriptItemLimit,
  requiredTurnTakeover,
  sessionDisplayName,
  TRANSCRIPT_WINDOW_MAX_ITEMS,
} from './ipc-validation/session';

export {
  requiredVisualizeCaptureRect,
  requiredVisualizeGestureTarget,
  requiredVisualizePanelSize,
  requiredVisualizeTabCommand,
} from './ipc-validation/visualize';

export {
  requiredLspDocumentInput,
  requiredLspRequestInput,
  requiredTextFileContent,
  requiredTextFileEncoding,
  requiredWorkspaceSearchOptions,
  requiredWorkspaceTextWrites,
} from './ipc-validation/workspace-and-lsp';
