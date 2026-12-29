// Settings → Display → Composer: the composer style row and its live preview,
// built like Settings → Theme's: hovering or focusing a style changes only the
// preview; pressing it applies the style.
import { useState, useSyncExternalStore } from 'react';
import {
  getComposerStyle,
  setComposerStyle,
  subscribeComposerStyle,
  type ComposerStyle,
} from '../composer-style-preference';
import { t } from '../i18n';
import { ActionButton, Group } from './capability-controls';
import type { PanelContext } from './capability-data';
import {
  COMPOSER_LAYOUT_CHIPS,
  getComposerLayoutPreferences,
  moveComposerLayoutChip,
  resetComposerLayoutSurface,
  subscribeComposerLayout,
  toggleComposerLayoutChip,
  type ComposerLayoutChipId,
  type ComposerLayoutSurface,
} from './composer-layout-store';
import { Segmented } from './skin-panel';
import './composer-style-preview.css';

const CHIP_LABELS: Record<ComposerLayoutChipId, string> = {
  usage: 'Usage',
  context: 'Context',
  time: 'Time',
  project: 'Project',
  'other-conversations': 'Other conversations',
  pr: 'PR',
  outputs: 'Outputs',
  schedules: 'Schedules',
  studio: 'Studio',
};

const SURFACE_OPTIONS: ReadonlyArray<{ value: ComposerLayoutSurface; label: string }> = [
  { value: 'pc-new', label: 'PC · New task' },
  { value: 'pc-chat', label: 'PC · Chat' },
  { value: 'phone-new', label: 'Phone · New task' },
  { value: 'phone-chat', label: 'Phone · Chat' },
];

// Sample figures: the preview shows the layout, not this device's usage.
const SAMPLE_USAGE = '27.4M · 87 tok/s · 98.1%';

// The built-in workflow's own name, which the composer shows untranslated.
const BUILTIN_WORKFLOW = 'Default';

function RouteSample() {
  return (
    <span className="csp-route">
      <svg viewBox="0 0 16 16" width="10" height="10" aria-hidden="true">
        <g fill="none" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round">
          <circle cx="8" cy="3.5" r="1.8" />
          <circle cx="3.5" cy="12.5" r="1.8" />
          <circle cx="12.5" cy="12.5" r="1.8" />
          <path d="M8 5.3v2.7M8 8L4.6 10.9M8 8l3.4 2.9" />
        </g>
      </svg>
      <span className="csp-workflow">{BUILTIN_WORKFLOW} · </span>
      {t('Swarm')}
    </span>
  );
}

function ModelSample() {
  return (
    <span className="csp-model">
      {t('Model')} <span className="csp-effort">High</span>
    </span>
  );
}

/** The two-row card: the typing band, then +, the model and send. */
function CardSample({ mic = false }: { mic?: boolean }) {
  return (
    <div className="csp-card">
      <div className="csp-band">{t('Message')}</div>
      <div className="csp-row">
        <span className="csp-plus">＋</span>
        <ModelSample />
        <span className="csp-gauge" />
        <span className="csp-actions">
          {mic && (
            <svg className="csp-mic" viewBox="0 0 16 16" width="10" height="10" aria-hidden="true">
              <g fill="none" stroke="currentColor" strokeWidth="1.6" strokeLinecap="round">
                <rect x="5.5" y="1.5" width="5" height="8.5" rx="2.5" />
                <path d="M3 7.5a5 5 0 0010 0M8 12.5v2" />
              </g>
            </svg>
          )}
          <span className="csp-send">↑</span>
        </span>
      </div>
    </div>
  );
}

function ComposerStylePreview({ style }: { style: ComposerStyle }) {
  const route = style === 'detail';
  const simple = style === 'simple';
  return (
    <div className="csp" role="img" aria-label={t('Composer style preview')} data-style={style}>
      <div className="csp-frame">
        <span className="csp-caption">PC</span>
        <div className="csp-pc">
          <div className="csp-bubble" data-me="true" />
          <div className="csp-bubble" />
          <div className="csp-bar">
            <span className="csp-plus">＋</span>
            <span className="csp-input" />
            <span className="csp-send">↑</span>
          </div>
          <div className="csp-line">
            {!simple && <span className="csp-usage">{SAMPLE_USAGE}</span>}
            <span className="csp-controls">
              {route && <RouteSample />}
              {route && <span className="csp-divider" />}
              <ModelSample />
              <span className="csp-gauge" />
            </span>
          </div>
        </div>
      </div>
      <div className="csp-frame">
        <span className="csp-caption">{t('Phone')}</span>
        <div className="csp-phone">
          <div className="csp-bubble" data-me="true" />
          <div className="csp-bubble" />
          <CardSample mic />
          {/* Simple's phone card has no line, but keeps its room: the previewed
              style must never change the preview's height, or the style control
              below it would move out from under a hovering pointer. */}
          <div className="csp-under" data-centred={route ? undefined : ''} data-spacer={simple ? '' : undefined}>
            {!simple && <span className="csp-usage">{SAMPLE_USAGE}</span>}
            {route && <RouteSample />}
          </div>
        </div>
      </div>
    </div>
  );
}

function ComposerLayoutChipsEditor({ pending }: { pending?: string }) {
  const layout = useSyncExternalStore(
    subscribeComposerLayout,
    getComposerLayoutPreferences,
    getComposerLayoutPreferences
  );
  const [surface, setSurface] = useState<ComposerLayoutSurface>('pc-chat');
  const activeChips = layout[surface];
  const disabled = Boolean(pending);

  return (
    <div className="composer-layout-editor" data-composer-layout-surface={surface}>
      <div className="easyhub-settings__row">
        <div className="easyhub-settings__copy">
          <span className="easyhub-settings__row-title">{t('Composer chips')}</span>
          <span className="easyhub-settings__row-desc">
            {t('Customize visible chips separately for PC, phone, New task, and active chat.')}
          </span>
        </div>
        <div className="settings-row-control">
          <ActionButton disabled={disabled} onClick={() => resetComposerLayoutSurface(surface)}>
            {t('Reset')}
          </ActionButton>
        </div>
      </div>
      <div className="composer-layout-surfaces" role="tablist" aria-label={t('Composer layout context')}>
        {SURFACE_OPTIONS.map((option) => (
          <button
            key={option.value}
            type="button"
            role="tab"
            aria-selected={surface === option.value}
            className={surface === option.value ? 'active' : undefined}
            onClick={() => setSurface(option.value)}
          >
            {t(option.label)}
          </button>
        ))}
      </div>
      <section className="composer-layout-preview" aria-label={t('Active composer chips preview')}>
        {activeChips.length > 0 ? (
          activeChips.map((chip, index) => (
            <span key={chip} className="composer-layout-preview-chip" data-chip={chip}>
              <span>{t(CHIP_LABELS[chip])}</span>
              <button
                type="button"
                disabled={disabled || index === 0}
                aria-label={t('Move {{chip}} left', { chip: t(CHIP_LABELS[chip]) })}
                onClick={() => moveComposerLayoutChip(surface, chip, -1)}
              >
                ←
              </button>
              <button
                type="button"
                disabled={disabled || index === activeChips.length - 1}
                aria-label={t('Move {{chip}} right', { chip: t(CHIP_LABELS[chip]) })}
                onClick={() => moveComposerLayoutChip(surface, chip, 1)}
              >
                →
              </button>
            </span>
          ))
        ) : (
          <span className="composer-layout-preview-empty">{t('No chips selected')}</span>
        )}
      </section>
      <div className="composer-layout-chip-toggles">
        {COMPOSER_LAYOUT_CHIPS.map((chip) => {
          const checked = activeChips.includes(chip);
          return (
            <label key={chip} className="composer-layout-chip-toggle">
              <input
                type="checkbox"
                checked={checked}
                disabled={disabled}
                onChange={() => toggleComposerLayoutChip(surface, chip)}
              />
              <span>{t(CHIP_LABELS[chip])}</span>
            </label>
          );
        })}
      </div>
    </div>
  );
}

/** The Composer group: the preview, then the style row and chip layout editor. Saved on this device. */
export function ComposerStyleGroup({ pending }: Pick<PanelContext, 'pending'>) {
  const style = useSyncExternalStore<ComposerStyle>(subscribeComposerStyle, getComposerStyle, () => 'detail');
  const [hover, setHover] = useState<ComposerStyle | null>(null);
  return (
    <Group title={t('Composer')}>
      <ComposerStylePreview style={hover ?? style} />
      <div className="easyhub-settings__row">
        <div className="easyhub-settings__copy">
          <span className="easyhub-settings__row-title">{t('Composer style')}</span>
          <span className="easyhub-settings__row-desc">{t('Choose how many controls appear in the composer.')}</span>
        </div>
        <div className="settings-row-control">
          <Segmented<ComposerStyle>
            label={t('Composer style')}
            value={style}
            disabled={Boolean(pending)}
            options={[
              { value: 'simple', label: t('Simple') },
              { value: 'basic', label: t('Normal') },
              { value: 'detail', label: t('Detailed') },
            ]}
            onChange={setComposerStyle}
            onPreview={setHover}
          />
        </div>
      </div>
      <ComposerLayoutChipsEditor pending={pending} />
    </Group>
  );
}
