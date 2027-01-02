import { CircleCheck, CircleX, TriangleAlert, X } from 'lucide-react';
import { useEffect, useLayoutEffect, useRef, useState } from 'react';
import { createPortal } from 'react-dom';
import { t } from './i18n';
import { providerDisplayName } from './provider-display';
import { record } from './record-utils';
import { scrimDismiss } from './scrim-dismiss';
import { resolveDesktopSlashCommand, type SettingsSection } from './slash-commands';
import { emptyStateHost } from './empty-state-host';

export type DoctorLevel = 'ok' | 'warn' | 'fail';

/** One clause of a check as the core states it: its English text, which is the catalog key, and its slots' values. */
export interface DoctorPhrase {
  text: string;
  args: Record<string, string>;
}

export interface DoctorCheck {
  id: string;
  label: string;
  level: DoctorLevel;
  detail: string;
  /** The detail's clauses; a core that sends none has only the English detail. */
  phrases: DoctorPhrase[];
  command: string;
  hint: string;
  hintPhrase: DoctorPhrase | null;
  /** Optional provider ID associated with a provider/auth check. */
  providerId?: string;
  /** Optional explicit auth/sign-in state reported by the runtime. */
  authState?: 'connected' | 'expired' | 'revoked' | 'lost' | 'unconfigured';
  /** Optional direct capability name for a one-click auto-fix. */
  fixCapability?: string;
  fixArgs?: unknown[];
  fixLabel?: string;
}

export interface DoctorContext {
  /** Whether at least one conversation currently uses a local runtime model.
   *  When false, missing local runtime model warnings are suppressed. */
  hasLocalModelConversation?: boolean;
  /** Provider IDs that were previously signed in and lost auth. Providers never
   *  configured by the user will not prompt sign-in. */
  previouslySignedInProviders?: readonly string[];
}

export interface DoctorReport {
  busy: boolean;
  checks: DoctorCheck[];
  summary: Record<DoctorLevel, number>;
}

function doctorPhrase(value: unknown): DoctorPhrase | null {
  const source = record(value);
  if (typeof source.text !== 'string' || !source.text) return null;
  const args = Object.entries(record(source.args)).filter(
    (entry): entry is [string, string] => typeof entry[1] === 'string'
  );
  return { text: source.text, args: Object.fromEntries(args) };
}

const phraseText = (phrase: DoctorPhrase) => t(phrase.text, phrase.args);

const LEVEL_ORDER: Record<DoctorLevel, number> = { fail: 0, warn: 1, ok: 2 };

const LOCAL_PROVIDER_IDS = new Set(['localProvider', 'local-provider', 'local_provider', 'localModel', 'local-model']);

function isLocalModelWarningCheck(entry: Record<string, unknown>, id: string, level: DoctorLevel): boolean {
  if (level !== 'warn') return false;
  if (!LOCAL_PROVIDER_IDS.has(id)) return false;
  const detail = String(entry.detail || '').toLowerCase();
  return (
    entry.missingModel === true ||
    entry.unusedLocalModel === true ||
    /no local|missing.*model|not running|not installed|no models|unavailable/i.test(detail) ||
    !detail
  );
}

function resolveLocalModelInUse(
  source: Record<string, unknown>,
  entry: Record<string, unknown>,
  context?: DoctorContext
): boolean | undefined {
  if (typeof entry.usedByConversations === 'number') return entry.usedByConversations > 0;
  if (typeof entry.inUse === 'boolean') return entry.inUse;
  if (entry.unusedLocalModel === true) return false;
  if (typeof context?.hasLocalModelConversation === 'boolean') return context.hasLocalModelConversation;
  if (typeof source.hasLocalModelConversation === 'boolean') return source.hasLocalModelConversation;
  if (typeof source.localModelInUse === 'boolean') return source.localModelInUse;
  if (typeof source.localModelConversations === 'number') return source.localModelConversations > 0;
  return undefined;
}

function resolveAuthState(entry: Record<string, unknown>): DoctorCheck['authState'] | undefined {
  const raw = String(entry.authState || '').toLowerCase();
  if (raw === 'expired' || raw === 'revoked' || raw === 'lost' || raw === 'unconfigured' || raw === 'connected') {
    return raw;
  }
  if (raw === 'not_configured' || raw === 'never_configured') return 'unconfigured';
  if (entry.reauthRequired === true || entry.expired === true) return 'expired';
  if (entry.revoked === true) return 'revoked';
  if (entry.neverConfigured === true || entry.previouslyAuthenticated === false) return 'unconfigured';
  if (entry.previouslyAuthenticated === true && entry.authenticated === false) return 'lost';
  return undefined;
}

function isUnconfiguredSignInPrompt(
  entry: Record<string, unknown>,
  providerId: string,
  authState: DoctorCheck['authState'] | undefined,
  previouslySignedIn?: ReadonlySet<string>
): boolean {
  if (authState === 'expired' || authState === 'revoked' || authState === 'lost') return false;
  if (authState === 'unconfigured') return true;
  if (previouslySignedIn && providerId) {
    const detail = String(entry.detail || '').toLowerCase();
    const looksLikeSignInPrompt =
      entry.signInPrompt === true || /sign in|not signed in|not connected|unauthenticated|login/i.test(detail);
    if (looksLikeSignInPrompt && !previouslySignedIn.has(providerId)) {
      return true;
    }
  }
  return false;
}

/** The runtime's runDoctor result: { busy } or { summary, checks }. Anything
 *  else (an older runtime's text report, a failed read) is not a report.
 *  Applies smart check rules:
 *  - Only warns about a missing local runtime model when at least one
 *    conversation uses a local model.
 *  - Only prompts sign-in where a previously working sign-in was lost, not for
 *    providers the user never configured. */
export function doctorReport(value: unknown, context?: DoctorContext): DoctorReport | null {
  const source = record(value);
  const summary: Record<DoctorLevel, number> = { ok: 0, warn: 0, fail: 0 };
  if (source.busy === true) return { busy: true, checks: [], summary };
  if (!Array.isArray(source.checks)) return null;

  const rawPrev = context?.previouslySignedInProviders ?? source.previouslySignedInProviders;
  const previouslySignedIn = Array.isArray(rawPrev)
    ? new Set(rawPrev.filter((id): id is string => typeof id === 'string' && Boolean(id)))
    : undefined;

  const checks = source.checks
    .map(record)
    .filter((entry) => typeof entry.id === 'string' && entry.id)
    .map((entry): DoctorCheck => {
      const id = String(entry.id);
      const fix = record(entry.fix);
      let level: DoctorLevel = entry.level === 'ok' || entry.level === 'fail' ? entry.level : 'warn';
      let detail = String(entry.detail || '');
      let phrases = (Array.isArray(entry.phrases) ? entry.phrases : []).flatMap((phrase) => doctorPhrase(phrase) ?? []);
      let command = typeof fix.command === 'string' ? fix.command : '';
      let hint = typeof fix.hint === 'string' ? fix.hint : '';
      let hintPhrase = doctorPhrase(fix.hintPhrase);
      const providerId =
        typeof entry.provider === 'string' && entry.provider
          ? entry.provider
          : typeof entry.providerId === 'string' && entry.providerId
            ? entry.providerId
            : id.startsWith('provider:')
              ? id.slice('provider:'.length)
              : id.startsWith('auth:')
                ? id.slice('auth:'.length)
                : '';
      const authState = resolveAuthState(entry);

      // Smart rule 1: only warn about a missing local runtime model when a
      // conversation actually uses a local model.
      if (isLocalModelWarningCheck(entry, id, level)) {
        const localInUse = resolveLocalModelInUse(source, entry, context);
        if (localInUse === false) {
          level = 'ok';
          detail = t('No conversations use a local model');
          phrases = [];
          command = '';
          hint = '';
          hintPhrase = null;
        }
      }

      // Smart rule 2: only prompt sign-in where a previously working sign-in
      // was lost (expired/revoked), never for providers the user never set up.
      if (level !== 'ok' && isUnconfiguredSignInPrompt(entry, providerId, authState, previouslySignedIn)) {
        level = 'ok';
        detail = t('Not configured');
        phrases = [];
        command = '';
        hint = '';
        hintPhrase = null;
      }

      summary[level] += 1;
      return {
        id,
        label: String(entry.label || id),
        level,
        detail,
        phrases,
        command,
        hint,
        hintPhrase,
        ...(providerId ? { providerId } : {}),
        ...(authState ? { authState } : {}),
        ...(typeof fix.capability === 'string' && fix.capability ? { fixCapability: fix.capability } : {}),
        ...(Array.isArray(fix.args) ? { fixArgs: fix.args } : {}),
        ...(typeof fix.label === 'string' && fix.label ? { fixLabel: fix.label } : {}),
      };
    })
    // Problems first; the runtime's order is kept within each level.
    .sort((a, b) => LEVEL_ORDER[a.level] - LEVEL_ORDER[b.level]);
  return { busy: false, checks, summary };
}

function humanizeInternalId(raw: string): string {
  const cleaned = raw
    .replace(/^(?:provider|auth|service|check|builtin)[:._-]/i, '')
    .replace(/([a-z0-9])([A-Z])/g, '$1 $2')
    .replace(/[-_]+/g, ' ')
    .trim();
  if (!cleaned) return raw;
  return cleaned.replace(/\b[a-z]/g, (ch) => ch.toUpperCase());
}

/** Human-readable service name for a doctor check — never raw internal IDs. */
export function doctorCheckDisplayName(check: Pick<DoctorCheck, 'id' | 'label' | 'providerId'>): string {
  switch (check.id) {
    case 'easyhub':
      return t('EasyHub');
    case 'node':
      return t('Node.js');
    case 'providers':
      return t('Providers');
    case 'mcp':
      return t('MCP');
    case 'memory':
      return t('Memory');
    case 'localProvider':
    case 'local-provider':
    case 'local_provider':
    case 'localModel':
    case 'local-model':
      return t('Local Provider');
    case 'builtins':
      return t('Built-ins');
    case 'voice':
      return t('Voice transcription');
    case 'automation':
      return t('Automations');
    case 'skills':
      return t('Skills');
    case 'plugins':
      return t('Plugins');
    case 'hooks':
      return t('Hooks');
    case 'data':
      return t('Data folder');
    case 'config':
      return t('Config file');
    case 'logs':
      return t('Logs');
    case 'sessionLog':
    case 'session-log':
    case 'session_log':
      return t('Session log');
    case 'acp':
    case 'acpAgents':
    case 'acp-antigravity':
    case 'acp-antigravity-cli':
    case 'antigravity':
      return t('Antigravity ACP');
    case 'git':
    case 'github':
      return t('Git & GitHub');
    case 'connection':
    case 'remote':
    case 'relay':
      return t('Remote connection');
    case 'update':
    case 'updater':
      return t('Updates');
    case 'bots':
    case 'agents':
      return t('Bots');
    case 'model-management':
    case 'models':
      return t('Model management');
    default: {
      if (check.providerId) {
        return providerDisplayName(check.providerId);
      }
      const mappedProvider = providerDisplayName(check.id);
      if (mappedProvider && mappedProvider.toLowerCase() !== check.id.toLowerCase()) {
        return mappedProvider;
      }
      if (check.label && check.label !== check.id) return check.label;
      return humanizeInternalId(check.id);
    }
  }
}

function LevelIcon({ level, size = 16 }: { level: DoctorLevel; size?: number }) {
  if (level === 'fail') return <CircleX size={size} aria-hidden="true" />;
  if (level === 'warn') return <TriangleAlert size={size} aria-hidden="true" />;
  return <CircleCheck size={size} aria-hidden="true" />;
}

const CHECK_ID_FIX_SECTION: Readonly<Record<string, SettingsSection>> = {
  providers: 'providers',
  acp: 'providers',
  acpAgents: 'providers',
  'acp-antigravity': 'providers',
  'acp-antigravity-cli': 'providers',
  antigravity: 'providers',
  localProvider: 'providers',
  'local-provider': 'providers',
  local_provider: 'providers',
  localModel: 'providers',
  'local-model': 'providers',
  mcp: 'mcp',
  memory: 'memory',
  voice: 'voice',
  skills: 'skills',
  plugins: 'plugins',
  connection: 'connection',
  remote: 'connection',
  relay: 'connection',
  update: 'update',
  updater: 'update',
  bots: 'bots',
  agents: 'bots',
  'model-management': 'model-management',
  models: 'model-management',
};

/** The settings page a check's one-click fix opens on the desktop, if any. */
export function doctorFixSection(check: DoctorCheck): SettingsSection | null {
  if (check.level === 'ok') return null;
  if (check.command.startsWith('/')) {
    const resolved = resolveDesktopSlashCommand(check.command.slice(1))?.settingsRow ?? null;
    if (resolved) return resolved;
  }
  if (
    check.providerId ||
    check.authState === 'expired' ||
    check.authState === 'revoked' ||
    check.authState === 'lost'
  ) {
    return 'providers';
  }
  return CHECK_ID_FIX_SECTION[check.id] ?? null;
}

function fixButtonLabel(check: DoctorCheck, section: SettingsSection | null): string {
  if (check.fixLabel) return t(check.fixLabel);
  if (check.authState === 'expired' || check.authState === 'revoked' || check.authState === 'lost') {
    return t('Sign in again');
  }
  if (check.fixCapability) return t('Fix');
  if (check.level === 'fail' && section) return t('Fix');
  return t('Open');
}

/** Z-index layer that places the Doctor overlay cleanly above Settings. */
export const DOCTOR_OVERLAY_Z_INDEX = 'calc(var(--mx-dialog-z-index, 1000) + 25)';

/**
 * /doctor — one card: the overall verdict and per-level counts on top, then
 * one row per check (problems first) with human-readable names and one-click
 * fix actions per failing check.
 */
export function DoctorBody({
  value,
  running,
  onRerun,
  onOpenSettings,
  onRunFix,
  context,
}: {
  value: unknown;
  running: boolean;
  onRerun: () => void;
  onOpenSettings?: (section: SettingsSection) => void;
  /** Optional one-click fix executor for checks providing a runtime fix capability. */
  onRunFix?: (capability: string, args: unknown[]) => Promise<unknown> | unknown;
  /** Optional local runtime & prior sign-in context for smart check filtering. */
  context?: DoctorContext;
}) {
  const surfaceRef = useRef<HTMLDivElement>(null);
  const [fixingId, setFixingId] = useState<string>('');

  // Ensure the hosting CommandSurface layer always stacks cleanly OVER Settings.
  useLayoutEffect(() => {
    const layer = surfaceRef.current?.closest<HTMLElement>('.easyhub-settings-layer');
    if (!layer) return undefined;
    const prevZIndex = layer.style.zIndex;
    const hadAttr = layer.hasAttribute('data-doctor-overlay');
    layer.setAttribute('data-doctor-overlay', 'true');
    layer.style.zIndex = DOCTOR_OVERLAY_Z_INDEX;
    return () => {
      if (!hadAttr) layer.removeAttribute('data-doctor-overlay');
      layer.style.zIndex = prevZIndex;
    };
  }, []);

  const report = doctorReport(value, context);
  let overall: DoctorLevel = 'ok';
  if (report?.summary.fail) overall = 'fail';
  else if (report?.summary.warn) overall = 'warn';
  let headline = t('Everything looks healthy');
  if (overall === 'fail') headline = t('Problems found');
  else if (overall === 'warn') headline = t('Some checks need attention');

  const handleFix = async (check: DoctorCheck, section: SettingsSection | null) => {
    if (check.fixCapability && onRunFix) {
      setFixingId(check.id);
      try {
        await onRunFix(check.fixCapability, check.fixArgs ?? []);
        onRerun();
      } finally {
        setFixingId('');
      }
      return;
    }
    if (section && onOpenSettings) {
      onOpenSettings(section);
    }
  };

  return (
    <div ref={surfaceRef} className="doctor-surface">
      {!report && (
        <p className="doctor-surface-note mx-empty-state" ref={emptyStateHost}>
          {t('No data available.')}
        </p>
      )}
      {report?.busy && (
        <p className="doctor-surface-note" role="status">
          {t('Another command is running. Try again when it finishes.')}
        </p>
      )}
      {report && !report.busy && (
        <>
          <div className="doctor-surface-summary" data-level={overall}>
            <LevelIcon level={overall} size={20} />
            <strong>{headline}</strong>
            <span className="doctor-surface-counts">
              {(['ok', 'warn', 'fail'] as const).map((level) => (
                <span key={level} data-level={level}>
                  <LevelIcon level={level} size={14} />
                  {report.summary[level]}
                </span>
              ))}
            </span>
          </div>
          <ul className="doctor-surface-list">
            {report.checks.map((check) => {
              const section = doctorFixSection(check);
              const canRunDirectFix = Boolean(check.level !== 'ok' && check.fixCapability && onRunFix);
              const canOpenFix = Boolean(section && onOpenSettings);
              const canFix = canRunDirectFix || canOpenFix;
              const hint =
                (check.hintPhrase ? phraseText(check.hintPhrase) : check.hint) || (!section && check.command) || '';
              const detail = check.phrases.length ? check.phrases.map(phraseText).join(' · ') : check.detail;
              const fixing = fixingId === check.id;
              return (
                <li key={check.id} className="doctor-check" data-level={check.level} data-check-id={check.id}>
                  <LevelIcon level={check.level} />
                  <div className="doctor-check-text">
                    <span className="doctor-check-label">{doctorCheckDisplayName(check)}</span>
                    <span className="doctor-check-detail">{detail}</span>
                    {hint && <span className="doctor-check-hint">{hint}</span>}
                  </div>
                  {canFix && (
                    <button
                      type="button"
                      className="doctor-check-fix"
                      disabled={running || Boolean(fixingId)}
                      onClick={() => void handleFix(check, section)}
                    >
                      {fixing ? t('Fixing…') : fixButtonLabel(check, section)}
                    </button>
                  )}
                </li>
              );
            })}
          </ul>
        </>
      )}
      <footer className="doctor-surface-actions">
        <button type="button" disabled={running || Boolean(fixingId)} onClick={onRerun}>
          {running ? t('Checking…') : t('Run diagnostics again')}
        </button>
      </footer>
    </div>
  );
}

/** Portaled Doctor modal overlay that stacks cleanly above Settings without
 *  unmounting or dismissing the underlying Settings view. */
export function DoctorOverlay({
  open,
  value,
  running,
  onRerun,
  onOpenSettings,
  onRunFix,
  onClose,
  context,
}: {
  open: boolean;
  value: unknown;
  running: boolean;
  onRerun: () => void;
  onOpenSettings?: (section: SettingsSection) => void;
  onRunFix?: (capability: string, args: unknown[]) => Promise<unknown> | unknown;
  onClose: () => void;
  context?: DoctorContext;
}) {
  const dialogRef = useRef<HTMLElement>(null);

  useEffect(() => {
    if (!open) return undefined;
    const prior = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    dialogRef.current?.focus();
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === 'Escape') {
        event.preventDefault();
        event.stopPropagation();
        onClose();
      }
    };
    window.addEventListener('keydown', onKeyDown, true);
    return () => {
      window.removeEventListener('keydown', onKeyDown, true);
      if (prior?.isConnected) prior.focus();
    };
  }, [open, onClose]);

  if (!open) return null;

  return createPortal(
    <div
      className="easyhub-settings-layer doctor-overlay-layer"
      data-doctor-overlay="true"
      data-modal-above=""
      style={{ zIndex: DOCTOR_OVERLAY_Z_INDEX }}
      {...scrimDismiss(onClose)}
    >
      <section
        ref={dialogRef}
        className="easyhub-settings command-surface"
        data-surface="doctor"
        role="dialog"
        aria-modal="true"
        aria-labelledby="doctor-overlay-title"
        tabIndex={-1}
      >
        <div className="easyhub-settings__panel">
          <header className="easyhub-settings__header">
            <h1 id="doctor-overlay-title">{t('Doctor')}</h1>
            <div className="command-surface-header-actions">
              <button
                type="button"
                className="easyhub-settings__close"
                aria-label={t('Close {{title}}', { title: t('Doctor') })}
                onClick={onClose}
              >
                <X size={16} aria-hidden="true" />
              </button>
            </div>
          </header>
          <div className="easyhub-settings__body">
            <DoctorBody
              value={value}
              running={running}
              onRerun={onRerun}
              onOpenSettings={onOpenSettings}
              onRunFix={onRunFix}
              context={context}
            />
          </div>
        </div>
      </section>
    </div>,
    document.body
  );
}
