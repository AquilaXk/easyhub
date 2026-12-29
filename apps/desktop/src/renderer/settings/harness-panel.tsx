// Settings → Harness configuration: system prompt rules, role rules,
// conditional rules with matching-model preview, per-tool immediate/on-demand
// switches per session type, live full-prompt preview, and background compaction.
import { ArrowDown, ArrowUp, Plus, Trash2 } from 'lucide-react';
import { useMemo, useState, useSyncExternalStore } from 'react';

import type { DesktopCapability, DesktopModelOption } from '../../shared/contract';
import { t } from '../i18n';
import { ActionButton, Group, SelectRow, ToggleRow } from './capability-controls';
import type { PanelContext } from './capability-data';
import {
  buildHarnessPromptPreview,
  getHarnessConfig,
  HARNESS_DEFAULT_TOOLS,
  HARNESS_ROLES,
  HARNESS_SESSION_TYPES,
  matchingModelsForRule,
  reorderList,
  saveHarnessConfig,
  subscribeHarnessConfig,
  type HarnessConditionalRule,
  type HarnessConfig,
  type HarnessPromptRule,
  type HarnessRoleId,
  type HarnessSessionType,
  type HarnessToolMode,
} from './harness-config-store';

const ROLE_LABELS: Record<HarnessRoleId, string> = {
  lead: 'Lead',
  bot: 'Bot',
  subagent: 'Subagent',
};

const SESSION_TYPE_LABELS: Record<HarnessSessionType, string> = {
  chat: 'Chat',
  task: 'Task',
  subagent: 'Subagent',
  bot: 'Bot',
};

const LANGUAGE_OPTIONS = [
  { value: 'auto', label: 'Match user language' },
  { value: 'en', label: 'English' },
  { value: 'ko', label: '한국어' },
  { value: 'ja', label: '日本語' },
  { value: 'zh-CN', label: '简体中文' },
  { value: 'es', label: 'Español' },
  { value: 'de', label: 'Deutsch' },
  { value: 'fr', label: 'Français' },
];

function useHarnessConfig(): HarnessConfig {
  return useSyncExternalStore(subscribeHarnessConfig, getHarnessConfig, getHarnessConfig);
}

function SystemRuleItem({
  rule,
  index,
  total,
  disabled,
  onUpdate,
  onMove,
  onDelete,
}: {
  rule: HarnessPromptRule;
  index: number;
  total: number;
  disabled: boolean;
  onUpdate(next: HarnessPromptRule): void;
  onMove(from: number, to: number): void;
  onDelete(id: string): void;
}) {
  return (
    <div className="harness-rule-card" data-rule-id={rule.id}>
      <div className="harness-rule-header">
        <input
          type="checkbox"
          checked={rule.enabled}
          disabled={disabled}
          aria-label={t('Enable rule {{title}}', { title: rule.title || rule.id })}
          onChange={(event) => onUpdate({ ...rule, enabled: event.currentTarget.checked })}
        />
        <input
          type="text"
          className="harness-rule-title"
          value={rule.title}
          disabled={disabled}
          placeholder={t('Rule title')}
          aria-label={t('Rule title')}
          onChange={(event) => onUpdate({ ...rule, title: event.currentTarget.value })}
        />
        <button
          type="button"
          className="icon-button"
          disabled={disabled || index === 0}
          aria-label={t('Move rule up')}
          onClick={() => onMove(index, index - 1)}
        >
          <ArrowUp size={14} aria-hidden="true" />
        </button>
        <button
          type="button"
          className="icon-button"
          disabled={disabled || index === total - 1}
          aria-label={t('Move rule down')}
          onClick={() => onMove(index, index + 1)}
        >
          <ArrowDown size={14} aria-hidden="true" />
        </button>
        <button
          type="button"
          className="icon-button"
          disabled={disabled}
          aria-label={t('Delete rule')}
          onClick={() => onDelete(rule.id)}
        >
          <Trash2 size={14} aria-hidden="true" />
        </button>
      </div>
      <textarea
        className="harness-rule-body"
        rows={2}
        value={rule.content}
        disabled={disabled}
        placeholder={t('Write instruction text…')}
        aria-label={t('Rule instruction')}
        onChange={(event) => onUpdate({ ...rule, content: event.currentTarget.value })}
      />
    </div>
  );
}

function ConditionalRuleCard({
  rule,
  models,
  disabled,
  onUpdate,
  onDelete,
}: {
  rule: HarnessConditionalRule;
  models: readonly DesktopModelOption[];
  disabled: boolean;
  onUpdate(next: HarnessConditionalRule): void;
  onDelete(id: string): void;
}) {
  const matched = useMemo(() => matchingModelsForRule(rule, models), [rule, models]);
  return (
    <div className="harness-conditional-card" data-conditional-rule-id={rule.id}>
      <div className="harness-rule-header">
        <input
          type="checkbox"
          checked={rule.enabled}
          disabled={disabled}
          aria-label={t('Enable conditional rule')}
          onChange={(event) => onUpdate({ ...rule, enabled: event.currentTarget.checked })}
        />
        <input
          type="text"
          value={rule.title}
          disabled={disabled}
          placeholder={t('Conditional rule name')}
          aria-label={t('Conditional rule name')}
          onChange={(event) => onUpdate({ ...rule, title: event.currentTarget.value })}
        />
        <button
          type="button"
          className="icon-button"
          disabled={disabled}
          aria-label={t('Delete conditional rule')}
          onClick={() => onDelete(rule.id)}
        >
          <Trash2 size={14} aria-hidden="true" />
        </button>
      </div>
      <div className="harness-condition-grid">
        <input
          type="text"
          value={rule.provider}
          disabled={disabled}
          placeholder={t('Provider (any)')}
          aria-label={t('Provider filter')}
          onChange={(event) => onUpdate({ ...rule, provider: event.currentTarget.value })}
        />
        <input
          type="text"
          value={rule.modelPattern}
          disabled={disabled}
          placeholder={t('Model pattern (e.g. claude-*)')}
          aria-label={t('Model pattern')}
          onChange={(event) => onUpdate({ ...rule, modelPattern: event.currentTarget.value })}
        />
        <select
          value={rule.role}
          disabled={disabled}
          aria-label={t('Role filter')}
          onChange={(event) => onUpdate({ ...rule, role: event.currentTarget.value as HarnessRoleId | 'any' })}
        >
          <option value="any">{t('Any role')}</option>
          {HARNESS_ROLES.map((role) => (
            <option key={role} value={role}>
              {t(ROLE_LABELS[role])}
            </option>
          ))}
        </select>
        <select
          value={rule.language}
          disabled={disabled}
          aria-label={t('Language filter')}
          onChange={(event) => onUpdate({ ...rule, language: event.currentTarget.value })}
        >
          <option value="any">{t('Any language')}</option>
          {LANGUAGE_OPTIONS.filter((opt) => opt.value !== 'auto').map((opt) => (
            <option key={opt.value} value={opt.value}>
              {opt.label}
            </option>
          ))}
        </select>
      </div>
      <textarea
        rows={2}
        value={rule.instruction}
        disabled={disabled}
        placeholder={t('Instruction applied when conditions match…')}
        aria-label={t('Conditional instruction')}
        onChange={(event) => onUpdate({ ...rule, instruction: event.currentTarget.value })}
      />
      <p className="harness-matching-models" data-matching-count={matched.length}>
        {matched.length > 0
          ? t('Matches {{count}} models: {{sample}}', {
              count: matched.length,
              sample: matched
                .slice(0, 4)
                .map((entry) => entry.display || entry.model)
                .join(', '),
            })
          : t('No connected models match this filter.')}
      </p>
    </div>
  );
}

export function HarnessPanel({ api, data, pending }: PanelContext) {
  const config = useHarnessConfig();
  const [activeRole, setActiveRole] = useState<HarnessRoleId>('lead');
  const [activeSessionType, setActiveSessionType] = useState<HarnessSessionType>('task');
  const disabled = Boolean(pending);
  const models = useMemo(
    () => (Array.isArray(data.models) ? (data.models as DesktopModelOption[]) : []),
    [data.models]
  );

  const commit = (next: HarnessConfig) => {
    const saved = saveHarnessConfig(next);
    // Sync gracefully with optional host capability when supported.
    void api
      ?.invokeCapability?.({
        capability: 'setHarnessConfig' as DesktopCapability,
        args: [saved],
      })
      .catch(() => undefined);
  };

  const addSystemRule = () => {
    const id = `rule-${Date.now().toString(36)}`;
    commit({
      ...config,
      systemRules: [...config.systemRules, { id, title: '', content: '', enabled: true }],
    });
  };

  const addConditionalRule = () => {
    const id = `cond-${Date.now().toString(36)}`;
    commit({
      ...config,
      conditionalRules: [
        ...config.conditionalRules,
        {
          id,
          title: '',
          provider: '',
          modelPattern: '*',
          role: 'any',
          language: 'any',
          instruction: '',
          enabled: true,
        },
      ],
    });
  };

  const setToolMode = (tool: string, mode: HarnessToolMode) => {
    commit({
      ...config,
      toolModes: {
        ...config.toolModes,
        [activeSessionType]: {
          ...config.toolModes[activeSessionType],
          [tool]: mode,
        },
      },
    });
  };

  const toggleBackgroundCompaction = (enabled: boolean) => {
    commit({ ...config, backgroundCompaction: enabled });
    void api
      ?.invokeCapability?.({
        capability: 'setAutoCompact' as DesktopCapability,
        args: [enabled],
      })
      .catch(() => undefined);
  };

  const previewText = useMemo(() => buildHarnessPromptPreview(config, { role: activeRole }), [config, activeRole]);

  return (
    <div className="harness-panel" data-harness-panel>
      <Group
        title={t('Harness defaults')}
        description={t('Configure response language, style, delegation, and background context compaction.')}
      >
        <SelectRow
          title={t('Response language')}
          value={config.responseLanguage}
          disabled={disabled}
          options={LANGUAGE_OPTIONS.map((opt) => ({ value: opt.value, label: t(opt.label) }))}
          onChange={(responseLanguage) => commit({ ...config, responseLanguage })}
        />
        <SelectRow
          title={t('Output style')}
          value={config.outputStyle}
          disabled={disabled}
          options={[
            { value: 'concise', label: t('Concise') },
            { value: 'detailed', label: t('Detailed') },
            { value: 'technical', label: t('Technical') },
            { value: 'teaching', label: t('Explanatory') },
          ]}
          onChange={(outputStyle) => commit({ ...config, outputStyle })}
        />
        <SelectRow
          title={t('Delegation mode')}
          value={config.delegationMode}
          disabled={disabled}
          options={[
            { value: 'direct', label: t('Direct') },
            { value: 'balanced', label: t('Balanced') },
            { value: 'swarm', label: t('Swarm') },
          ]}
          onChange={(delegationMode) => commit({ ...config, delegationMode })}
        />
        <ToggleRow
          title={t('Background compaction')}
          description={t('Compact older session context in the background before the window fills.')}
          checked={config.backgroundCompaction}
          disabled={disabled}
          onChange={toggleBackgroundCompaction}
        />
      </Group>

      <Group
        title={t('System prompt rules')}
        description={t('Edit, reorder, enable, or remove system prompt rules applied to new turns.')}
      >
        <div className="harness-rule-list">
          {config.systemRules.map((rule, index) => (
            <SystemRuleItem
              key={rule.id}
              rule={rule}
              index={index}
              total={config.systemRules.length}
              disabled={disabled}
              onUpdate={(updated) =>
                commit({
                  ...config,
                  systemRules: config.systemRules.map((entry) => (entry.id === updated.id ? updated : entry)),
                })
              }
              onMove={(from, to) => commit({ ...config, systemRules: reorderList(config.systemRules, from, to) })}
              onDelete={(id) =>
                commit({
                  ...config,
                  systemRules: config.systemRules.filter((entry) => entry.id !== id),
                })
              }
            />
          ))}
        </div>
        <ActionButton disabled={disabled} onClick={addSystemRule}>
          <Plus size={14} aria-hidden="true" /> {t('Add rule')}
        </ActionButton>
      </Group>

      <Group title={t('Role rules')} description={t('Customize guidance for Lead, Bot, and Subagent roles.')}>
        <div className="harness-tabs" role="tablist" aria-label={t('Role rules')}>
          {HARNESS_ROLES.map((role) => (
            <button
              key={role}
              type="button"
              role="tab"
              aria-selected={activeRole === role}
              className={activeRole === role ? 'active' : undefined}
              onClick={() => setActiveRole(role)}
            >
              {t(ROLE_LABELS[role])}
            </button>
          ))}
        </div>
        <textarea
          className="harness-role-textarea"
          rows={3}
          disabled={disabled}
          aria-label={t('{{role}} role instructions', { role: t(ROLE_LABELS[activeRole]) })}
          value={config.roleRules[activeRole]}
          onChange={(event) =>
            commit({
              ...config,
              roleRules: { ...config.roleRules, [activeRole]: event.currentTarget.value },
            })
          }
        />
      </Group>

      <Group
        title={t('Conditional rules')}
        description={t('Apply extra instructions only for matching providers, models, roles, or languages.')}
      >
        {config.conditionalRules.map((rule) => (
          <ConditionalRuleCard
            key={rule.id}
            rule={rule}
            models={models}
            disabled={disabled}
            onUpdate={(updated) =>
              commit({
                ...config,
                conditionalRules: config.conditionalRules.map((entry) => (entry.id === updated.id ? updated : entry)),
              })
            }
            onDelete={(id) =>
              commit({
                ...config,
                conditionalRules: config.conditionalRules.filter((entry) => entry.id !== id),
              })
            }
          />
        ))}
        <ActionButton disabled={disabled} onClick={addConditionalRule}>
          <Plus size={14} aria-hidden="true" /> {t('Add conditional rule')}
        </ActionButton>
      </Group>

      <Group
        title={t('Tool loading per session type')}
        description={t('Choose whether each tool is loaded immediately or on demand.')}
      >
        <div className="harness-tabs" role="tablist" aria-label={t('Session type')}>
          {HARNESS_SESSION_TYPES.map((sessionType) => (
            <button
              key={sessionType}
              type="button"
              role="tab"
              aria-selected={activeSessionType === sessionType}
              className={activeSessionType === sessionType ? 'active' : undefined}
              onClick={() => setActiveSessionType(sessionType)}
            >
              {t(SESSION_TYPE_LABELS[sessionType])}
            </button>
          ))}
        </div>
        <div className="harness-tool-matrix">
          {HARNESS_DEFAULT_TOOLS.map((tool) => {
            const mode = config.toolModes[activeSessionType]?.[tool] ?? 'on-demand';
            return (
              <SelectRow
                key={tool}
                title={tool}
                value={mode}
                disabled={disabled}
                options={[
                  { value: 'immediate', label: t('Immediate') },
                  { value: 'on-demand', label: t('On demand') },
                ]}
                onChange={(next) => setToolMode(tool, next as HarnessToolMode)}
              />
            );
          })}
        </div>
      </Group>

      <Group
        title={t('Live full-prompt preview')}
        description={t('Preview assembled instructions for the selected role ({{role}}).', {
          role: t(ROLE_LABELS[activeRole]),
        })}
      >
        <pre className="harness-prompt-preview" data-harness-preview>
          {previewText || t('No active instructions.')}
        </pre>
      </Group>
    </div>
  );
}
