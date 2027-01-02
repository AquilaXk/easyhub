import { AlertTriangle, GitFork, Wrench } from 'lucide-react';
import { useState } from 'react';
import type { Snapshot } from './desktop-types';
import { t } from './i18n';

export interface DamagedSessionInfo {
  damaged: boolean;
  reason: string;
}

/** Detects whether a session snapshot reports a damaged/corrupted history requiring repair or fork. */
export function resolveDamagedSessionState(snapshot: Snapshot | null | undefined): DamagedSessionInfo | null {
  if (!snapshot) return null;
  const record = snapshot as Record<string, unknown>;
  const health = typeof record.sessionHealth === 'string' ? record.sessionHealth.toLowerCase() : '';
  const isDamaged =
    record.damaged === true || record.corrupted === true || health === 'damaged' || health === 'corrupted';
  if (!isDamaged) return null;
  const rawReason =
    (typeof record.damageReason === 'string' && record.damageReason.trim()) ||
    (typeof record.corruptionReason === 'string' && record.corruptionReason.trim()) ||
    '';
  return {
    damaged: true,
    reason: rawReason,
  };
}

export function DamagedSessionBanner({
  sessionId,
  reason,
  onRepair,
  onFork,
}: {
  sessionId: string;
  reason?: string;
  onRepair?: (sessionId: string) => Promise<void> | void;
  onFork?: (sessionId: string) => Promise<void> | void;
}) {
  const [busyAction, setBusyAction] = useState<'repair' | 'fork' | null>(null);
  const [actionError, setActionError] = useState('');

  const runAction = async (kind: 'repair' | 'fork', handler?: (id: string) => Promise<void> | void) => {
    if (!handler || busyAction !== null) return;
    setBusyAction(kind);
    setActionError('');
    try {
      await handler(sessionId);
    } catch (error) {
      setActionError(error instanceof Error ? error.message : String(error || t('Action failed.')));
    } finally {
      setBusyAction(null);
    }
  };

  return (
    <section
      className="damaged-session-banner"
      data-damaged-session-banner="true"
      role="alert"
      aria-label={t('Damaged session')}
    >
      <div className="damaged-session-banner-copy">
        <AlertTriangle size={16} aria-hidden="true" className="damaged-session-banner-icon" />
        <div className="damaged-session-banner-text">
          <strong>{t('This session appears damaged')}</strong>
          <span>
            {reason || t('Repair the session history in place, or fork into a clean new session to keep working.')}
          </span>
          {actionError && <small className="damaged-session-banner-error">{actionError}</small>}
        </div>
      </div>
      <div className="damaged-session-banner-actions">
        <button
          type="button"
          className="damaged-session-btn damaged-session-btn--repair"
          data-damaged-action="repair"
          disabled={busyAction !== null || !onRepair}
          onClick={() => void runAction('repair', onRepair)}
        >
          <Wrench size={14} aria-hidden="true" />
          <span>{busyAction === 'repair' ? t('Repairing…') : t('Repair')}</span>
        </button>
        <button
          type="button"
          className="damaged-session-btn damaged-session-btn--fork"
          data-damaged-action="fork"
          disabled={busyAction !== null || !onFork}
          onClick={() => void runAction('fork', onFork)}
        >
          <GitFork size={14} aria-hidden="true" />
          <span>{busyAction === 'fork' ? t('Forking…') : t('Fork into new session')}</span>
        </button>
      </div>
    </section>
  );
}
