import {
  optionalPlainRecord,
  requireAllowedKeys,
  requiredCapabilityRequest,
  TURN_REVIEW_CAPABILITY_ARITY,
  validateTurnCapabilityArgs,
} from '../../shared/capability-request';
import {
  DESKTOP_CAPABILITIES,
  DESKTOP_READ_CAPABILITIES,
  type DesktopCapability,
  type DesktopCapabilityReadRequest,
  type DesktopCapabilityRequest,
} from '../../shared/contract';
import { HEARTBEAT_INTERVAL_CHOICES } from '../../shared/desktop-runtime/runtime/shared/heartbeat-interval.mjs';
import { requiredString } from '../../shared/scm-input';
import { requiredSessionId, requiredSessionIds } from '../desktop-state';
import { IMPORT_CAPABILITY_ARITY, isImportCapability, validateImportCapabilityArgs } from '../import-validation';
import {
  isWorktreeCapability,
  validateWorktreeCapabilityArgs,
  WORKTREE_CAPABILITY_ARITY,
} from '../worktree-validation';
import {
  CUSTOM_PROVIDER_ID,
  requiredCustomModelPatch,
  requiredCustomProviderInput,
  requiredModelPreferences,
} from './custom-provider';

const CAPABILITY_SET = new Set<string>(DESKTOP_CAPABILITIES);
const READ_CAPABILITY_SET = new Set<string>(DESKTOP_READ_CAPABILITIES);
const BOOLEAN_FIRST_CAPABILITIES = new Set<DesktopCapability>([
  'setAutoUpdate',
  'setRecapEnabled',
  'setAiSessionTitles',
  'setCacheWarmingEnabled',
  'setHeartbeatEnabled',
  'setReactionsEnabled',
  'setWebSearchEnabled',
  'setMemoryToolsEnabled',
  'toggleVoice',
]);
const BOOLEAN_SECOND_CAPABILITIES = new Set<DesktopCapability>([
  'setMcpServerEnabled',
  'setPluginEnabled',
  'setScheduleEnabled',
  'setWebhookEnabled',
  'setBuiltinToolEnabled',
  'setDeveloperOption',
]);
const PROVIDER_SETUP_OPTION_KEYS = new Set(['force', 'refresh', 'unlockKeychain', 'recheckKeychain']);
const SKILLS_STATUS_OPTION_KEYS = new Set(['projectPath', 'scoped']);
const TOGGLEABLE_BUILTIN_TOOLS = new Set([
  'git',
  'office',
  'localProvider',
  'tidy',
  'autoEffort',
  'visualize',
  'media',
  'acpAgents',
]);
const INSTALLABLE_BUILTIN_FEATURES = new Set([
  'git',
  'memory',
  'office',
  'localProvider',
  'tidy',
  'autoEffort',
  'acpAgents',
]);
const orList = (names: ReadonlySet<string>): string => {
  const list = [...names];
  return `${list.slice(0, -1).join(', ')}, or ${list.at(-1)}`;
};

export const CAPABILITY_ARITY = {
  restoreQueued: [0, 2],
  rewindToItem: [1, 1],
  retryFailedTurn: [2, 2],
  setEffort: [1, 1],
  setToolMode: [1, 1],
  getAutoClear: [0, 0],
  setAutoClear: [0, 1],
  getUpdateSettings: [0, 0],
  setAutoUpdate: [1, 1],
  checkForUpdate: [0, 1],
  runUpdateNow: [0, 0],
  getUpdateStatus: [0, 0],
  getProfile: [0, 0],
  setProfile: [0, 1],
  getCompactionSettings: [0, 0],
  setCompactionSettings: [0, 1],
  getRecapSettings: [0, 0],
  setRecapEnabled: [1, 1],
  getSessionTitleSettings: [0, 0],
  setAiSessionTitles: [1, 1],
  getCacheWarmingSettings: [0, 0],
  setCacheWarmingEnabled: [1, 1],
  getHeartbeatSettings: [0, 0],
  setHeartbeatEnabled: [1, 1],
  setHeartbeatInterval: [1, 1],
  noteUserInput: [1, 1],
  noteDraftProviders: [1, 1],
  getReactionSettings: [0, 0],
  setReactionsEnabled: [1, 1],
  getToolModuleSettings: [0, 0],
  setWebSearchEnabled: [1, 1],
  setInstructionFiles: [1, 1],
  setAutoEffortBase: [1, 1],
  setMemoryToolsEnabled: [1, 1],
  getDeveloperSettings: [0, 0],
  getNetworkProxy: [0, 1],
  setNetworkProxy: [1, 2],
  testNetworkProxy: [0, 1],
  setDeveloperOption: [2, 2],
  setBuiltinToolEnabled: [2, 2],
  installBuiltinFeature: [1, 2],
  getTidyEngineStatus: [0, 0],
  getTidyInstallStatus: [0, 0],
  installLocalProviderModel: [1, 1],
  startLocalProviderInstallation: [1, 2],
  cancelLocalProviderInstallation: [1, 1],
  discardLocalProviderInstallation: [1, 2],
  setLocalProviderIdleTtl: [1, 1],
  setLocalProviderContext: [2, 2],
  getLocalProviderModelDetails: [1, 1],
  startLocalProviderModelMaintenance: [2, 2],
  deleteLocalProviderModel: [1, 1],
  getVoiceStatus: [0, 0],
  toggleVoice: [1, 1],
  claimSetupRequest: [2, 2],
  isSetupRequestActive: [2, 2],
  completeSetupRequest: [3, 3],
  agentControl: [0, 1],
  listStoppableShellJobs: [0, 0],
  stopShellJobs: [0, 0],
  listShellJobs: [0, 0],
  releaseShellJob: [1, 1],
  goalControl: [0, 1],
  toolsStatus: [0, 1],
  getSystemShell: [0, 0],
  setSystemShell: [1, 1],
  mcpStatus: [0, 0],
  getMcpServerConfig: [1, 1],
  reconnectMcp: [0, 0],
  addMcpServer: [1, 1],
  addConnectorAccount: [1, 1],
  saveMcpServer: [1, 1],
  removeMcpServer: [1, 1],
  setMcpServerEnabled: [2, 2],
  beginMcpOAuthLogin: [1, 2],
  getMcpOAuthLoginStatus: [1, 2],
  cancelMcpOAuthLogin: [1, 1],
  completeMcpOAuthLogin: [2, 2],
  signOutMcpServer: [1, 1],
  probeMcpServerAuth: [1, 1],
  getDisabledSkills: [0, 0],
  setDisabledSkills: [1, 1],
  setSkillEnabled: [2, 2],
  setExtensionScope: [2, 3],
  skillsStatus: [0, 1],
  skillContent: [1, 1],
  addSkill: [1, 1],
  saveSkill: [1, 1],
  removeSkill: [1, 1],
  reloadSkills: [0, 0],
  pluginsStatus: [0, 0],
  reloadPlugins: [0, 0],
  addPlugin: [1, 1],
  updatePlugin: [1, 1],
  setPluginEnabled: [2, 2],
  removePlugin: [1, 1],
  enablePluginMcp: [1, 1],
  contextStatus: [0, 1],
  inheritancePreflight: [0, 2],
  memoryControl: [0, 1],
  recall: [1, 2],
  runDoctor: [0, 0],
  compact: [0, 0],
  askSide: [1, 2],
  cancelSide: [0, 0],
  listPresets: [0, 0],
  setModel: [1, 1],
  getWebSearchRoute: [0, 0],
  listWebSearchModels: [0, 1],
  setWebSearchRoute: [1, 1],
  listAgents: [0, 0],
  listWorkflows: [0, 0],
  getOutputStyle: [0, 0],
  listOutputStyles: [0, 0],
  setOutputStyle: [1, 1],
  setWorkflow: [1, 2],
  listInstructionFiles: [0, 0],
  getInstructionFile: [2, 2],
  saveInstructionFile: [1, 1],
  resetInstructionFile: [2, 3],
  getOrchestrationMode: [0, 0],
  getConfiguredOrchestrationMode: [0, 0],
  setOrchestrationMode: [1, 2],
  getWorkflowPack: [1, 1],
  saveWorkflowPack: [1, 1],
  createWorkflow: [1, 1],
  deleteWorkflow: [1, 1],
  getAgentDefinition: [1, 1],
  getAgentAvatarImage: [1, 1],
  archivedAgentIdentities: [1, 1],
  getAgentConnectors: [1, 1],
  listConnectorTools: [1, 1],
  setAgentConnectors: [2, 2],
  setAgentConnectorEnabled: [3, 3],
  getProjectConnectors: [1, 1],
  setProjectConnectorEnabled: [3, 3],
  setAgentConnectorToolPermission: [4, 4],
  getAgentAlwaysAllowedTools: [1, 1],
  getAgentConnectorTools: [1, 1],
  getAgentPermissions: [1, 1],
  setAgentPermission: [3, 3],
  recordAgentApprovalAudit: [3, 3],
  getLeadPersona: [0, 0],
  saveLeadPersona: [1, 1],
  getLeadAgentBody: [0, 0],
  saveLeadAgentBody: [1, 1],
  getLeadStatus: [0, 0],
  getLeadAppearance: [0, 0],
  setLeadAppearance: [1, 1],
  getBotOrder: [0, 0],
  setBotOrder: [1, 1],
  setLeadCreated: [1, 2],
  saveLeadIdentity: [1, 1],
  saveAgentDefinition: [1, 1],
  deleteAgentDefinition: [1, 1],
  restoreAgentDefinition: [1, 1],
  getTheme: [0, 0],
  setTheme: [1, 2],
  setAgentRoute: [2, 2],
  setRoute: [1, 1],
  listProviders: [0, 0],
  listProviderModels: [0, 1],
  getProviderSetup: [0, 1],
  getProviderAccounts: [1, 1],
  updateProviderAccounts: [2, 2],
  getUsageDashboard: [0, 1],
  getUsageStats: [0, 1],
  getUsageRequests: [0, 1],
  getQuotaHistory: [0, 1],
  getSessionUsage: [0, 1],
  consumeCodexRateLimitResetCredit: [1, 1],
  clearSessionChangeHistory: [0, 0],
  getOnboardingStatus: [0, 0],
  skipOnboarding: [0, 0],
  completeOnboarding: [0, 1],
  saveStarterGuideState: [1, 1],
  loginOAuthProvider: [1, 1],
  beginOAuthProviderLogin: [1, 2],
  getOAuthProviderLoginStatus: [1, 1],
  completeOAuthProviderLogin: [2, 2],
  cancelOAuthProviderLogin: [1, 1],
  saveProviderApiKey: [2, 3],
  saveCustomProvider: [1, 1],
  saveCustomProviderKey: [2, 2],
  removeCustomProvider: [1, 1],
  updateCustomProviderModel: [3, 3],
  setModelPreferences: [2, 2],
  testCustomProvider: [1, 1],
  checkCustomProviderKeyEnv: [1, 1],
  discoverCustomProviderModels: [1, 1],
  saveOpenAIUsageSessionKey: [1, 1],
  authenticateProvider: [2, 2],
  forgetProviderAuth: [1, 2],
  getChannelSetup: [0, 0],
  setWebhookConfig: [1, 1],
  saveSchedule: [1, 1],
  deleteSchedule: [1, 1],
  setScheduleEnabled: [2, 2],
  runScheduleNow: [1, 1],
  runWebhookNow: [1, 1],
  retryRoutineDelivery: [2, 2],
  testWebhook: [1, 1],
  saveWebhook: [1, 1],
  deleteWebhook: [1, 1],
  setWebhookEnabled: [2, 2],
  clear: [0, 0],
  transcribeAudio: [1, 1],
  prepareTranscription: [0, 0],
  resizeImage: [1, 1],
  stageAttachmentOriginal: [1, 1],
  imageRecovery: [1, 1],
  listMediaLanes: [0, 1],
  listMediaAssets: [0, 1],
  readMediaAsset: [1, 2],
  cacheMediaThumbnail: [2, 2],
  resolveMediaFile: [1, 2],
  getMediaJob: [1, 1],
  getMediaDefault: [1, 1],
  setMediaDefault: [1, 1],
  getMediaPins: [0, 0],
  setMediaPin: [1, 1],
  getMediaPrice: [1, 1],
  getDreaminaConnector: [0, 0],
  setDreaminaConnector: [1, 1],
  startMediaJob: [1, 1],
  cancelMediaJob: [1, 1],
  deleteMediaAsset: [1, 1],
  deleteMediaAssets: [1, 1],
  listMediaBoards: [0, 0],
  createMediaBoard: [1, 1],
  renameMediaBoard: [2, 2],
  deleteMediaBoard: [1, 1],
  setMediaAssetBoard: [2, 2],
  openMediaAsset: [1, 1],
  openMediaFolder: [0, 1],
  ...TURN_REVIEW_CAPABILITY_ARITY,
  ...WORKTREE_CAPABILITY_ARITY,
  ...IMPORT_CAPABILITY_ARITY,
} as const satisfies Record<DesktopCapability, readonly [number, number]>;

// Mirrors the runtime schema (src/session-runtime/starter-guide-state.mjs).
const STARTER_GUIDE_STEPS = new Set(['provider', 'project', 'workflow', 'extensions', 'remote']);

function requiredStarterGuideState(value: unknown): void {
  if (!value || typeof value !== 'object' || Array.isArray(value)) {
    throw new TypeError('starter guide state must be an object.');
  }
  const state = value as Record<string, unknown>;
  requireAllowedKeys(state, new Set(['closed', 'welcomed', 'visited']), 'starter guide state');
  if (typeof state.closed !== 'boolean' || typeof state.welcomed !== 'boolean') {
    throw new TypeError('starter guide closed and welcomed must be booleans.');
  }
  if (
    !Array.isArray(state.visited) ||
    state.visited.length > STARTER_GUIDE_STEPS.size * 2 ||
    state.visited.some((step) => typeof step !== 'string' || !STARTER_GUIDE_STEPS.has(step))
  ) {
    throw new TypeError('starter guide visited must list known steps.');
  }
}

/** Whether a path is absolute on the host: the host's own check on the desktop, either syntax on the phone. */
export type AbsolutePathCheck = (path: string) => boolean;

export function requiredCapabilityRequestUsing(
  value: unknown,
  isAbsolutePath: AbsolutePathCheck
): DesktopCapabilityRequest {
  return requiredCapabilityRequest(value, {
    known: (name): name is DesktopCapability => CAPABILITY_SET.has(name),
    arity: (capability) => CAPABILITY_ARITY[capability],
    validate: (capability, args, input) => validateCapabilityArgs(capability, args, input, isAbsolutePath),
    sessionId: requiredSessionId,
  });
}

function validateCapabilityArgs(
  capability: DesktopCapability,
  args: unknown[],
  input: Record<string, unknown>,
  isAbsolutePath: AbsolutePathCheck
): void {
  if (capability === 'retryFailedTurn') {
    const target = requiredSessionId(args[0]);
    requiredString(args[1], 'turn key', 512);
    if (input.sessionId !== target) throw new TypeError('retry session must match the addressed session.');
  }
  if (isWorktreeCapability(capability)) validateWorktreeCapabilityArgs(capability, args);
  if (isImportCapability(capability)) validateImportCapabilityArgs(capability, args);
  if (capability === 'contextStatus' && args.length) validateContextStatusArgs(args[0]);
  if (capability === 'getSessionUsage' && args.length) validateSessionUsageArgs(args[0]);
  if (capability === 'getUsageRequests' && args.length) validateUsageRequestsArgs(args[0]);
  validateSettingCapabilityArgs(capability, args);
  validateLocalProviderCapabilityArgs(capability, args);
  validateCredentialCapabilityArgs(capability, args);
  validateTurnCapabilityArgs(capability, args);
  validateMediaBoardCapabilityArgs(capability, args);
  if (capability === 'getProviderSetup' && args[0] !== undefined) {
    const options = optionalPlainRecord(args[0]);
    if (
      !options ||
      Object.entries(options).some(
        ([key, option]) => !PROVIDER_SETUP_OPTION_KEYS.has(key) || typeof option !== 'boolean'
      )
    ) {
      throw new TypeError('provider setup options are invalid.');
    }
  }
  if (capability === 'setSkillEnabled') {
    requiredString(args[0], 'skill key', 4_096);
    if (typeof args[1] !== 'boolean') throw new TypeError('enabled must be a boolean.');
  }
  // A new-task draft asks for skills as its selected Project would see them.
  // Only an absolute path passes here; the host then resolves it to a
  // registered Project (or its managed worktree) and refuses anything else.
  // A draft with no Project names the empty project identity, as creating
  // that task does: the host answers for the task workspace.
  // `scoped: true` is a session asking about its own folder.
  if (capability === 'skillsStatus' && args.length) {
    const options = optionalPlainRecord(args[0]);
    if (!options) throw new TypeError('skills status options are invalid.');
    requireAllowedKeys(options, SKILLS_STATUS_OPTION_KEYS, 'skills status options');
    if (options.scoped !== undefined) {
      if (options.scoped !== true) throw new TypeError('skills status scoped must be true.');
      if (typeof input.sessionId !== 'string' || !input.sessionId) {
        throw new TypeError("skills status scoped needs the session's threadId.");
      }
      if (options.projectPath === undefined) return;
    }
    if (options.projectPath === '') return;
    const projectPath = requiredString(options.projectPath, 'projectPath', 4_096);
    if (!isAbsolutePath(projectPath) || projectPath.includes('\0')) throw new TypeError('projectPath is invalid.');
  }
}

function validateContextStatusArgs(options: unknown): void {
  if (!options || typeof options !== 'object' || Array.isArray(options)) {
    throw new TypeError('context inspection options must be an object.');
  }
  const inspection = options as Record<string, unknown>;
  requireAllowedKeys(inspection, new Set(['inspect', 'entryId', 'revision']), 'context inspection');
  if (inspection.inspect !== true) throw new TypeError('context inspection requires inspect: true.');
  if (inspection.entryId !== undefined) {
    requiredString(inspection.entryId, 'context entry id', 128);
    requiredString(inspection.revision, 'context revision', 64);
  } else if (inspection.revision !== undefined) {
    throw new TypeError('context revision requires an entry id.');
  }
}

/** The request log's page bound and filter values (usage-ledger-requests.mjs). */
const MAX_USAGE_REQUEST_PAGE = 200;
const MAX_USAGE_REQUEST_CURSOR_LENGTH = 200;
const MAX_USAGE_REQUEST_MODEL_LENGTH = 300;
const USAGE_REQUEST_STATUSES = new Set(['completed', 'substituted', 'retried', 'failed']);
// The statistics periods (usage-stats-period.mjs); the runtime checks the
// calendar itself, this keeps the shapes.
const USAGE_PERIOD_VIEWS = new Set(['hour', '7d', 'day', 'week', 'month', 'year', 'all', 'custom']);
const USAGE_PERIOD_DAY = /^\d{4}-\d{2}-\d{2}$/;
const USAGE_PERIOD_CLOCK = /^\d{2}:\d{2}(?::\d{2})?$/;

function validateUsageRequestsArgs(options: unknown): void {
  const request = optionalPlainRecord(options);
  if (!request) throw new TypeError('request log options must be an object.');
  requireAllowedKeys(
    request,
    new Set([
      'view',
      'anchor',
      'startDay',
      'endDay',
      'startTime',
      'endTime',
      'status',
      'model',
      'cursor',
      'limit',
      'asOf',
    ]),
    'request log options'
  );
  // The first page's time, pinned for later pages. Shape only: the runtime that
  // produced it (possibly a remote one) checks it against its own clock.
  if (
    request.asOf !== undefined &&
    (typeof request.asOf !== 'number' || !Number.isFinite(request.asOf) || request.asOf <= 0)
  ) {
    throw new TypeError('request log asOf must be a positive timestamp.');
  }
  if (request.view !== undefined && !USAGE_PERIOD_VIEWS.has(request.view as string)) {
    throw new TypeError('request log view is unknown.');
  }
  for (const key of ['anchor', 'startDay', 'endDay'] as const) {
    if (request[key] !== undefined && (typeof request[key] !== 'string' || !USAGE_PERIOD_DAY.test(request[key]))) {
      throw new TypeError(`request log ${key} must be a YYYY-MM-DD date.`);
    }
  }
  for (const key of ['startTime', 'endTime'] as const) {
    if (request[key] !== undefined && (typeof request[key] !== 'string' || !USAGE_PERIOD_CLOCK.test(request[key]))) {
      throw new TypeError(`request log ${key} must be a HH:MM time.`);
    }
  }
  if (request.status !== undefined && !USAGE_REQUEST_STATUSES.has(request.status as string)) {
    throw new TypeError('request log status is unknown.');
  }
  if (request.model !== undefined) requiredString(request.model, 'request log model', MAX_USAGE_REQUEST_MODEL_LENGTH);
  if (request.cursor !== undefined)
    requiredString(request.cursor, 'request log cursor', MAX_USAGE_REQUEST_CURSOR_LENGTH);
  if (
    request.limit !== undefined &&
    (!Number.isInteger(request.limit) ||
      (request.limit as number) < 1 ||
      (request.limit as number) > MAX_USAGE_REQUEST_PAGE)
  ) {
    throw new TypeError(`request log limit must be an integer from 1 to ${MAX_USAGE_REQUEST_PAGE}.`);
  }
}

/** The agent sessions whose ledger totals the composer island reads beside its own. */
const MAX_SESSION_USAGE_IDS = 64;
function validateSessionUsageArgs(options: unknown): void {
  const request = optionalPlainRecord(options);
  if (!request) throw new TypeError('session usage options must be an object.');
  requireAllowedKeys(request, new Set(['sessionIds', 'agents']), 'session usage options');
  if (request.sessionIds !== undefined) requiredSessionIds(request.sessionIds, MAX_SESSION_USAGE_IDS);
  if (request.agents !== undefined && typeof request.agents !== 'boolean') {
    throw new TypeError('session usage agents must be a boolean.');
  }
}

/** The shape only; the runtime validates the values (an invalid address is rejected there and not stored). */
function validateNetworkProxyPatch(patch: unknown): void {
  const record = optionalPlainRecord(patch);
  if (!record) throw new TypeError('network proxy settings must be an object.');
  requireAllowedKeys(record, new Set(['mode', 'url', 'exceptions']), 'network proxy settings');
  if (!Object.keys(record).length) throw new TypeError('network proxy settings require at least one setting.');
  for (const key of ['mode', 'url', 'exceptions']) {
    if (record[key] !== undefined && typeof record[key] !== 'string') {
      throw new TypeError(`network proxy ${key} must be a string.`);
    }
  }
}

function validateSettingCapabilityArgs(capability: DesktopCapability, args: readonly unknown[]): void {
  if (BOOLEAN_FIRST_CAPABILITIES.has(capability) && typeof args[0] !== 'boolean') {
    throw new TypeError(`${capability} requires a boolean value.`);
  }
  if (capability === 'noteUserInput' && (typeof args[0] !== 'number' || !Number.isFinite(args[0]) || args[0] <= 0)) {
    throw new TypeError('noteUserInput requires a positive time in milliseconds.');
  }
  if (capability === 'noteDraftProviders') {
    if (!Array.isArray(args[0]) || args[0].length > 32) {
      throw new TypeError('noteDraftProviders requires an array of provider ids.');
    }
    for (const provider of args[0]) requiredString(provider, 'draft provider id', 128);
  }
  if (capability === 'setHeartbeatInterval' && !HEARTBEAT_INTERVAL_CHOICES.includes(args[0] as number)) {
    throw new TypeError(`setHeartbeatInterval requires ${HEARTBEAT_INTERVAL_CHOICES.join(', ')} minutes.`);
  }
  if (capability === 'setInstructionFiles' && !['all', 'agents', 'claude', 'off'].includes(args[0] as string)) {
    throw new TypeError('setInstructionFiles requires all, agents, claude, or off.');
  }
  if (capability === 'setAutoEffortBase' && !['low', 'medium', 'high'].includes(args[0] as string)) {
    throw new TypeError('setAutoEffortBase requires low, medium, or high.');
  }
  if (BOOLEAN_SECOND_CAPABILITIES.has(capability) && typeof args[1] !== 'boolean') {
    throw new TypeError(`${capability} requires a boolean value.`);
  }
  if (capability === 'setBuiltinToolEnabled' && !TOGGLEABLE_BUILTIN_TOOLS.has(args[0] as string)) {
    throw new TypeError(`setBuiltinToolEnabled requires ${orList(TOGGLEABLE_BUILTIN_TOOLS)}.`);
  }
  if (capability === 'setDeveloperOption') requiredString(args[0], 'developer option id', 128);
  if (capability === 'setNetworkProxy') validateNetworkProxyPatch(args[0]);
  if (capability === 'getNetworkProxy' || capability === 'testNetworkProxy' || capability === 'setNetworkProxy') {
    const options = capability === 'setNetworkProxy' ? args[1] : args[0];
    if (options !== undefined) {
      const record = optionalPlainRecord(options);
      if (!record) throw new TypeError(`${capability} options must be an object.`);
      requireAllowedKeys(record, new Set(['provider']), `${capability} options`);
      if (record.provider !== undefined) requiredString(record.provider, 'network proxy provider', 128);
    }
  }
  if (capability === 'installBuiltinFeature' && !INSTALLABLE_BUILTIN_FEATURES.has(args[0] as string)) {
    throw new TypeError(`installBuiltinFeature requires ${orList(INSTALLABLE_BUILTIN_FEATURES)}.`);
  }
  if (capability === 'installBuiltinFeature' && args[1] !== undefined) {
    const engines = (args[1] as { engines?: unknown } | null)?.engines;
    if (
      args[0] !== 'tidy' ||
      !Array.isArray(engines) ||
      engines.length === 0 ||
      engines.length > 16 ||
      !engines.every((id) => typeof id === 'string' && /^[a-z0-9_-]{1,64}$/.test(id))
    ) {
      throw new TypeError('installBuiltinFeature options accept only engines:[ids] for tidy.');
    }
  }
  if (capability === 'setModel') requiredString(args[0], 'model selector', 512);
}

const MEDIA_BOARD_NAME_MAX = 120;
const MEDIA_ID_MAX = 128;
const MEDIA_BOARD_MOVE_MAX = 10_000;

function validateMediaBoardCapabilityArgs(capability: DesktopCapability, args: readonly unknown[]): void {
  if (capability === 'createMediaBoard') requiredString(args[0], 'board name', MEDIA_BOARD_NAME_MAX);
  if (capability === 'renameMediaBoard' || capability === 'deleteMediaBoard') {
    requiredString(args[0], 'board id', MEDIA_ID_MAX);
  }
  if (capability === 'renameMediaBoard') requiredString(args[1], 'board name', MEDIA_BOARD_NAME_MAX);
  if (capability === 'setMediaAssetBoard') {
    const ids = args[0];
    if (!Array.isArray(ids) || !ids.length || ids.length > MEDIA_BOARD_MOVE_MAX) {
      throw new TypeError('asset ids must be a non-empty array.');
    }
    for (const id of ids) requiredString(id, 'asset id', MEDIA_ID_MAX);
    // Only null takes results out of a board; anything else names one.
    if (args[1] !== null) requiredString(args[1], 'board id', MEDIA_ID_MAX);
  }
}

function validateLocalProviderCapabilityArgs(capability: DesktopCapability, args: readonly unknown[]): void {
  if (capability === 'startLocalProviderInstallation') {
    if (args[0] !== 'runtime' && args[0] !== 'model') throw new TypeError('phase must be runtime or model.');
    if (args[0] === 'model') requiredString(args[1], 'modelId', 512);
    else if (args[1] !== undefined) throw new TypeError('runtime installation does not accept modelId.');
  }
  if (capability === 'cancelLocalProviderInstallation') requiredString(args[0], 'jobId', 128);
  if (capability === 'discardLocalProviderInstallation') {
    if (!['runtime', 'model', 'verify', 'repair'].includes(args[0] as string))
      throw new TypeError('phase must be runtime, model, verify or repair.');
    if (args[0] !== 'runtime') requiredString(args[1], 'modelId', 512);
    else if (args[1] !== undefined) throw new TypeError('runtime installation does not accept modelId.');
  }
  if (capability === 'setLocalProviderContext') {
    requiredString(args[0], 'modelId', 512);
    if (args[1] !== null && (!Number.isSafeInteger(args[1]) || Number(args[1]) < 16384)) {
      throw new TypeError('Context size must be null (automatic) or an integer of at least 16384 tokens.');
    }
  }
  if (capability === 'getLocalProviderModelDetails' || capability === 'startLocalProviderModelMaintenance')
    requiredString(args[0], 'modelId', 512);
  if (capability === 'deleteLocalProviderModel') requiredString(args[0], 'confirmationToken', 128);
  if (capability === 'startLocalProviderModelMaintenance' && args[1] !== 'verify' && args[1] !== 'repair') {
    throw new TypeError('operation must be verify or repair.');
  }
  if (
    capability === 'setLocalProviderIdleTtl' &&
    (typeof args[0] !== 'number' || !Number.isInteger(args[0]) || args[0] < 0 || args[0] > 86400)
  ) {
    throw new TypeError('idleTtlSeconds must be an integer from 0 to 86400.');
  }
}

function validateSecret(secret: unknown, name: string): void {
  if (typeof secret !== 'string' || !secret.trim() || secret.length > 65_536) {
    throw new TypeError(`${name} is invalid.`);
  }
}

function validateVertexSettings(settings: unknown, secret: unknown, adc: boolean): void {
  const options = optionalPlainRecord(settings);
  if (!options) throw new TypeError('Vertex AI settings are invalid.');
  if (
    options.authMode !== undefined &&
    options.authMode !== 'service-account' &&
    options.authMode !== 'api-key' &&
    !adc
  ) {
    throw new TypeError('Vertex AI authentication mode is invalid.');
  }
  if (adc && secret !== '') throw new TypeError('Vertex AI gcloud login takes no key.');
  if (options.location !== undefined && options.location !== '') {
    requiredString(options.location, 'Vertex AI location', 63);
    if (!/^[a-z0-9-]+$/.test(String(options.location))) throw new TypeError('Vertex AI location is invalid.');
  }
  if (options.projectId !== undefined && options.projectId !== '') {
    requiredString(options.projectId, 'Vertex AI project ID', 128);
    if (!/^[a-zA-Z0-9._:-]+$/.test(String(options.projectId))) throw new TypeError('Vertex AI project ID is invalid.');
  }
}

function validateCredentialCapabilityArgs(capability: DesktopCapability, args: readonly unknown[]): void {
  // A Vertex AI gcloud login (ADC) save sends no secret at all.
  const vertexAdc = capability === 'saveProviderApiKey' && optionalPlainRecord(args[2])?.authMode === 'adc';
  if ((capability === 'saveProviderApiKey' || capability === 'authenticateProvider') && !vertexAdc) {
    validateSecret(args[1], 'provider secret');
  }
  if (capability === 'saveProviderApiKey' && args[2] !== undefined) {
    if (args[0] !== 'vertex-ai') throw new TypeError('Provider settings are only supported for Vertex AI.');
    validateVertexSettings(args[2], args[1], vertexAdc);
  }
  if (
    capability === 'saveCustomProvider' ||
    capability === 'testCustomProvider' ||
    capability === 'discoverCustomProviderModels'
  ) {
    requiredCustomProviderInput(args[0], capability === 'discoverCustomProviderModels');
  }
  if (capability === 'checkCustomProviderKeyEnv') requiredString(args[0], 'environment variable name', 128);
  if (capability === 'saveStarterGuideState') requiredStarterGuideState(args[0]);
  if (capability === 'updateCustomProviderModel') requiredCustomModelPatch(args[0], args[1], args[2]);
  if (capability === 'setModelPreferences') requiredModelPreferences(args[0], args[1]);
  if (capability === 'removeCustomProvider') requiredString(args[0], 'custom provider id', 128);
  if (capability === 'saveCustomProviderKey') {
    if (typeof args[0] !== 'string' || !CUSTOM_PROVIDER_ID.test(args[0])) {
      throw new TypeError('custom provider id is invalid.');
    }
    validateSecret(args[1], 'provider secret');
  }
  if (capability === 'saveOpenAIUsageSessionKey') {
    validateSecret(args[0], 'secret');
  }
}

export function requiredCapabilityReadRequestsUsing(
  value: unknown,
  isAbsolutePath: AbsolutePathCheck
): DesktopCapabilityReadRequest[] {
  if (!Array.isArray(value) || value.length > 32) {
    throw new TypeError('capability read batch is invalid.');
  }
  return value.map((entry) => {
    const request = requiredCapabilityRequestUsing(entry, isAbsolutePath);
    if (!READ_CAPABILITY_SET.has(request.capability)) {
      throw new TypeError(`capability ${request.capability} is not read-only.`);
    }
    return request as DesktopCapabilityReadRequest;
  });
}
