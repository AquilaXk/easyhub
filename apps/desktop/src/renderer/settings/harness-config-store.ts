// Settings → Harness configuration state: system prompt rules, role rules,
// conditional rules (provider/model/role/language), per-tool immediate vs
// on-demand switches per session type, and background compaction preference.
// Persists locally on this device and syncs cleanly to optional host config RPCs.
import type { DesktopModelOption } from '../../shared/contract';
import { safeLocalStorage } from '../local-storage';

export type HarnessRoleId = 'lead' | 'bot' | 'subagent';
export type HarnessSessionType = 'chat' | 'task' | 'subagent' | 'bot';
export type HarnessToolMode = 'immediate' | 'on-demand';

export interface HarnessPromptRule {
  id: string;
  title: string;
  content: string;
  enabled: boolean;
}

export interface HarnessConditionalRule {
  id: string;
  title: string;
  provider: string;
  modelPattern: string;
  role: HarnessRoleId | 'any';
  language: string;
  instruction: string;
  enabled: boolean;
}

export interface HarnessConfig {
  responseLanguage: string;
  outputStyle: string;
  delegationMode: string;
  backgroundCompaction: boolean;
  systemRules: HarnessPromptRule[];
  roleRules: Record<HarnessRoleId, string>;
  conditionalRules: HarnessConditionalRule[];
  toolModes: Record<HarnessSessionType, Record<string, HarnessToolMode>>;
}

export const HARNESS_STORAGE_KEY = 'easyhub.desktop.harness-config.v1';
const HARNESS_CHANGE_EVENT = 'easyhub:harness-config-changed';

export const HARNESS_ROLES: readonly HarnessRoleId[] = ['lead', 'bot', 'subagent'];
export const HARNESS_SESSION_TYPES: readonly HarnessSessionType[] = ['chat', 'task', 'subagent', 'bot'];
export const HARNESS_DEFAULT_TOOLS = [
  'web_search',
  'browser_use',
  'computer_use',
  'mcp_tools',
  'code_graph',
  'visualize',
  'studio_media',
] as const;

export const DEFAULT_HARNESS_CONFIG: HarnessConfig = {
  responseLanguage: 'auto',
  outputStyle: 'concise',
  delegationMode: 'balanced',
  backgroundCompaction: true,
  systemRules: [
    {
      id: 'rule-direct',
      title: 'Direct and grounded answers',
      content: 'Verify claims against local workspace files before stating conclusions.',
      enabled: true,
    },
    {
      id: 'rule-safety',
      title: 'Confirm destructive actions',
      content: 'Ask before running irreversible file deletions, force pushes, or external writes.',
      enabled: true,
    },
  ],
  roleRules: {
    lead: 'Coordinate tasks, verify diffs, and keep responses concise.',
    bot: 'Stay conversational, surface reminders clearly, and escalate risky requests.',
    subagent: 'Stay strictly within the assigned file scope and report verified evidence.',
  },
  conditionalRules: [],
  toolModes: {
    chat: {
      web_search: 'immediate',
      browser_use: 'on-demand',
      computer_use: 'on-demand',
      mcp_tools: 'on-demand',
      code_graph: 'immediate',
      visualize: 'on-demand',
      studio_media: 'on-demand',
    },
    task: {
      web_search: 'immediate',
      browser_use: 'immediate',
      computer_use: 'on-demand',
      mcp_tools: 'immediate',
      code_graph: 'immediate',
      visualize: 'on-demand',
      studio_media: 'on-demand',
    },
    subagent: {
      web_search: 'on-demand',
      browser_use: 'on-demand',
      computer_use: 'on-demand',
      mcp_tools: 'on-demand',
      code_graph: 'immediate',
      visualize: 'on-demand',
      studio_media: 'on-demand',
    },
    bot: {
      web_search: 'immediate',
      browser_use: 'on-demand',
      computer_use: 'on-demand',
      mcp_tools: 'immediate',
      code_graph: 'on-demand',
      visualize: 'on-demand',
      studio_media: 'on-demand',
    },
  },
};

function sanitizeSystemRules(raw: unknown): HarnessPromptRule[] {
  if (!Array.isArray(raw)) return DEFAULT_HARNESS_CONFIG.systemRules.map((rule) => ({ ...rule }));
  const out: HarnessPromptRule[] = [];
  for (const item of raw) {
    if (!item || typeof item !== 'object') continue;
    const entry = item as Partial<HarnessPromptRule>;
    if (typeof entry.id !== 'string' || !entry.id.trim()) continue;
    out.push({
      id: entry.id.trim(),
      title: typeof entry.title === 'string' ? entry.title : '',
      content: typeof entry.content === 'string' ? entry.content : '',
      enabled: entry.enabled !== false,
    });
  }
  return out;
}

function sanitizeConditionalRules(raw: unknown): HarnessConditionalRule[] {
  if (!Array.isArray(raw)) return [];
  const out: HarnessConditionalRule[] = [];
  for (const item of raw) {
    if (!item || typeof item !== 'object') continue;
    const entry = item as Partial<HarnessConditionalRule>;
    if (typeof entry.id !== 'string' || !entry.id.trim()) continue;
    const role = entry.role === 'lead' || entry.role === 'bot' || entry.role === 'subagent' ? entry.role : 'any';
    out.push({
      id: entry.id.trim(),
      title: typeof entry.title === 'string' ? entry.title : '',
      provider: typeof entry.provider === 'string' ? entry.provider.trim() : '',
      modelPattern: typeof entry.modelPattern === 'string' ? entry.modelPattern.trim() : '',
      role,
      language: typeof entry.language === 'string' ? entry.language.trim() : 'any',
      instruction: typeof entry.instruction === 'string' ? entry.instruction : '',
      enabled: entry.enabled !== false,
    });
  }
  return out;
}

function sanitizeToolModes(raw: unknown): Record<HarnessSessionType, Record<string, HarnessToolMode>> {
  const input = raw && typeof raw === 'object' ? (raw as Record<string, unknown>) : {};
  const result = {} as Record<HarnessSessionType, Record<string, HarnessToolMode>>;
  for (const sessionType of HARNESS_SESSION_TYPES) {
    const base = { ...DEFAULT_HARNESS_CONFIG.toolModes[sessionType] };
    const stored = input[sessionType];
    if (stored && typeof stored === 'object') {
      for (const [tool, mode] of Object.entries(stored as Record<string, unknown>)) {
        if (mode === 'immediate' || mode === 'on-demand') base[tool] = mode;
      }
    }
    result[sessionType] = base;
  }
  return result;
}

export function normalizeHarnessConfig(raw: unknown): HarnessConfig {
  const data = raw && typeof raw === 'object' ? (raw as Partial<HarnessConfig>) : {};
  const roleInput: Partial<Record<HarnessRoleId, string>> =
    data.roleRules && typeof data.roleRules === 'object' ? data.roleRules : {};
  return {
    responseLanguage:
      typeof data.responseLanguage === 'string' && data.responseLanguage ? data.responseLanguage : 'auto',
    outputStyle: typeof data.outputStyle === 'string' && data.outputStyle ? data.outputStyle : 'concise',
    delegationMode: typeof data.delegationMode === 'string' && data.delegationMode ? data.delegationMode : 'balanced',
    backgroundCompaction:
      typeof data.backgroundCompaction === 'boolean'
        ? data.backgroundCompaction
        : DEFAULT_HARNESS_CONFIG.backgroundCompaction,
    systemRules: sanitizeSystemRules(data.systemRules),
    roleRules: {
      lead: typeof roleInput.lead === 'string' ? roleInput.lead : DEFAULT_HARNESS_CONFIG.roleRules.lead,
      bot: typeof roleInput.bot === 'string' ? roleInput.bot : DEFAULT_HARNESS_CONFIG.roleRules.bot,
      subagent: typeof roleInput.subagent === 'string' ? roleInput.subagent : DEFAULT_HARNESS_CONFIG.roleRules.subagent,
    },
    conditionalRules: sanitizeConditionalRules(data.conditionalRules),
    toolModes: sanitizeToolModes(data.toolModes),
  };
}

let cachedRaw: string | null = null;
let cachedConfig: HarnessConfig = DEFAULT_HARNESS_CONFIG;

export function getHarnessConfig(): HarnessConfig {
  const raw = safeLocalStorage()?.getItem(HARNESS_STORAGE_KEY) ?? null;
  if (raw === cachedRaw) return cachedConfig;
  cachedRaw = raw;
  if (!raw) {
    cachedConfig = DEFAULT_HARNESS_CONFIG;
    return cachedConfig;
  }
  try {
    cachedConfig = normalizeHarnessConfig(JSON.parse(raw));
  } catch {
    cachedConfig = DEFAULT_HARNESS_CONFIG;
  }
  return cachedConfig;
}

export function saveHarnessConfig(next: HarnessConfig): HarnessConfig {
  const normalized = normalizeHarnessConfig(next);
  const serialized = JSON.stringify(normalized);
  cachedRaw = serialized;
  cachedConfig = normalized;
  safeLocalStorage()?.setItem(HARNESS_STORAGE_KEY, serialized);
  if (typeof window !== 'undefined') {
    window.dispatchEvent(new window.Event(HARNESS_CHANGE_EVENT));
  }
  return normalized;
}

export function subscribeHarnessConfig(listener: () => void): () => void {
  if (typeof window === 'undefined') return () => undefined;
  const onStorage = (event: StorageEvent) => {
    if (event.key === HARNESS_STORAGE_KEY) listener();
  };
  window.addEventListener(HARNESS_CHANGE_EVENT, listener);
  window.addEventListener('storage', onStorage);
  return () => {
    window.removeEventListener(HARNESS_CHANGE_EVENT, listener);
    window.removeEventListener('storage', onStorage);
  };
}

/** Moves an item in an array from `fromIndex` to `toIndex`, returning a new array. */
export function reorderList<T>(items: readonly T[], fromIndex: number, toIndex: number): T[] {
  if (fromIndex < 0 || toIndex < 0 || fromIndex >= items.length || toIndex >= items.length || fromIndex === toIndex) {
    return [...items];
  }
  const copy = [...items];
  const [moved] = copy.splice(fromIndex, 1);
  copy.splice(toIndex, 0, moved);
  return copy;
}

/** Matches a model pattern (`*` wildcards or substring, case-insensitive) without ReDoS risk. */
export function matchesModelPattern(modelId: string, pattern: string): boolean {
  const clean = pattern.trim().toLowerCase();
  if (!clean || clean === '*') return true;
  const target = modelId.toLowerCase();
  const segments = clean.split('*').filter(Boolean);
  if (segments.length === 0) return true;
  let cursor = 0;
  for (const segment of segments) {
    const found = target.indexOf(segment, cursor);
    if (found < 0) return false;
    cursor = found + segment.length;
  }
  if (!clean.startsWith('*') && !target.startsWith(segments[0])) return false;
  if (!clean.endsWith('*') && !target.endsWith(segments[segments.length - 1])) return false;
  return true;
}

/** Returns connected models matching a conditional rule's provider + model pattern. */
export function matchingModelsForRule(
  rule: Pick<HarnessConditionalRule, 'provider' | 'modelPattern'>,
  models: readonly Pick<DesktopModelOption, 'provider' | 'model' | 'display'>[]
): Array<Pick<DesktopModelOption, 'provider' | 'model' | 'display'>> {
  const providerFilter = rule.provider.trim().toLowerCase();
  return models.filter((option) => {
    if (providerFilter && providerFilter !== 'any' && option.provider.toLowerCase() !== providerFilter) return false;
    return matchesModelPattern(option.model, rule.modelPattern);
  });
}

/** Assembles the live full-prompt preview for a target role/provider/model/language context. */
export function buildHarnessPromptPreview(
  config: HarnessConfig,
  context: { role: HarnessRoleId; provider?: string; model?: string } = { role: 'lead' }
): string {
  const sections: string[] = [];
  const enabledRules = config.systemRules.filter((rule) => rule.enabled && rule.content.trim());
  if (enabledRules.length > 0) {
    sections.push(
      `## System Rules\n${enabledRules
        .map((rule) =>
          rule.title.trim() ? `- **${rule.title.trim()}**: ${rule.content.trim()}` : `- ${rule.content.trim()}`
        )
        .join('\n')}`
    );
  }
  if (config.responseLanguage && config.responseLanguage !== 'auto') {
    sections.push(`## Response Language\nAlways reply in: ${config.responseLanguage}`);
  }
  sections.push(
    `## Style & Delegation\nOutput style: ${config.outputStyle} · Delegation mode: ${config.delegationMode}`
  );
  const roleBody = config.roleRules[context.role]?.trim();
  if (roleBody) {
    sections.push(`## Role (${context.role})\n${roleBody}`);
  }
  const activeConditional = config.conditionalRules.filter((rule) => {
    if (!rule.enabled || !rule.instruction.trim()) return false;
    if (rule.role !== 'any' && rule.role !== context.role) return false;
    if (rule.language && rule.language !== 'any' && rule.language !== config.responseLanguage) return false;
    if (
      rule.provider &&
      rule.provider !== 'any' &&
      context.provider &&
      rule.provider.toLowerCase() !== context.provider.toLowerCase()
    ) {
      return false;
    }
    if (rule.modelPattern && context.model && !matchesModelPattern(context.model, rule.modelPattern)) return false;
    return true;
  });
  if (activeConditional.length > 0) {
    sections.push(
      `## Conditional Rules\n${activeConditional
        .map((rule) => `- ${rule.title ? `[${rule.title}] ` : ''}${rule.instruction.trim()}`)
        .join('\n')}`
    );
  }
  return sections.join('\n\n');
}
