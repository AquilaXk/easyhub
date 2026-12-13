import { useContext, useEffect, useRef, useState } from 'react';

import type { DesktopBrowserLoginStatus, ToolApprovalDecision } from '../../shared/contract';
import { approvalCardModel, approvalChainLabel } from '../approval-card-model';
import { type ApprovalButton, ApprovalPrompt, noteApprovalDecision } from '../approval-prompt';
import { requestBrowserImport } from '../browser-page-request';
import type { ScreenNotice } from '../ErrorNotice';
import { t } from '../i18n';
import { MarkdownSessionContext } from '../MarkdownLink';
import { ProgressSpinner } from '../ProgressSpinner';
import {
  type ApprovalCardProps,
  desktopApi,
  laterIds,
  loginStatuses,
  noteApprovalOwner,
  releaseApprovalCardState,
  useApprovalCardEnd,
  useControlReady,
  useOwnerChip,
  useRequester,
} from './state';

function NeedGlyph() {
  return (
    <svg className="question-need" width="14" height="14" viewBox="0 0 24 24" aria-hidden="true">
      <circle cx="12" cy="12" r="8" fill="none" stroke="currentColor" strokeWidth="2.6" />
      <circle cx="12" cy="12" r="3.3" fill="currentColor" />
    </svg>
  );
}

export function ApprovalPendingChip({
  label,
  agentMode,
  onOpen,
}: {
  label: string;
  agentMode: boolean;
  onOpen: () => void;
}) {
  return (
    <button
      type="button"
      className="question-chip"
      data-agent-mode={agentMode || undefined}
      aria-label={t('Open approval')}
      onClick={onOpen}
    >
      <NeedGlyph />
      <span>{t('Approval pending · {{action}}', { action: label })}</span>
      <span className="question-chip-open">{t('Open')}</span>
    </button>
  );
}

type LoginRow = { label: string; action: 'open' | 'fill' | 'reimport' | 'cancel'; disabled?: boolean };

/** The sign-in takeover's buttons and heading for where its window stands. */
function loginCardView({
  local,
  choosing,
  settled,
  status,
  picked,
  controlReady,
  site,
}: {
  local: boolean;
  choosing: boolean;
  settled: ApprovalCardProps['settled'];
  status: DesktopBrowserLoginStatus;
  picked: string;
  controlReady: boolean;
  site: string;
}): { rows: LoginRow[]; title: string } {
  const state = status.state;
  const cancel: LoginRow = { label: choosing ? t('Not now') : t('Cancel'), action: 'cancel' };
  let rows: LoginRow[] = [];
  if (!local) {
    // A phone: the sign-in happens on the PC, but the takeover can end here.
    rows = settled ? [] : [cancel];
  } else if (choosing) {
    // Until the agent has stopped, nothing that opens or fills the page can be chosen.
    const yourself: LoginRow = { label: t('Sign in yourself'), action: 'open', disabled: !controlReady };
    rows = picked
      ? [{ label: t('Sign in with this account'), action: 'fill', disabled: !controlReady }, yourself, cancel]
      : [yourself, cancel];
  } else if (!settled && (state === 'idle' || state === 'closed')) {
    const label = state === 'closed' ? t('Sign in again…') : t('Sign in…');
    rows = [{ label, action: 'open', disabled: !controlReady }, cancel];
  } else if (!settled && state === 'refused') {
    rows = [{ label: t('Import again from Chrome'), action: 'reimport' }, cancel];
  }
  let title = t('{{site}} sign-in required', { site });
  if (!local) {
    title = t('Sign in on your PC');
  } else if (state === 'done' || settled?.approved) {
    title = t('Signed in');
  } else if (state === 'closed') {
    title = t('Not signed in');
  } else if (state === 'refused') {
    title = t('{{site}} does not allow sign-in in this window', { site: status.provider || site });
  }
  return { rows, title };
}

export function BrowserLoginCard({
  approval,
  resolve,
  agentMode = false,
  settled = null,
  site,
  hostSessionId = '',
}: ApprovalCardProps & { site: string }) {
  const id = String(approval.id ?? '');
  const browserSessionId = useContext(MarkdownSessionContext);
  const sessionId = String(approval.sessionId || browserSessionId || '');
  const { faceAgentId } = useRequester(approval, agentMode);
  const owner = useOwnerChip(approval, hostSessionId, approvalChainLabel(approval.chain));
  const model = approvalCardModel(approval);
  // Saved logins are offered only with the page they may be filled into.
  const accounts = model.fillId ? model.accounts : [];
  // The picked saved login ('' = 다른 계정 입력: sign in by hand).
  const [picked, setPicked] = useState(() => accounts[0]?.id ?? '');
  const api = desktopApi();
  const local = Boolean(sessionId && api?.browserLoginOpen);
  const [decided, setDecided] = useState(false);
  const ended = Boolean(settled) || decided;
  const ownerSessionId = sessionId || hostSessionId;
  const controlReady = useControlReady(id, sessionId, local && !ended);
  const [status, setStatus] = useState<DesktopBrowserLoginStatus>(() => loginStatuses.get(id) ?? { state: 'idle' });
  const [later, setLater] = useState(() => laterIds.has(id));
  const [resolving, setResolving] = useState(false);
  const [error, setError] = useState<ScreenNotice>('');
  const mounted = useRef(true);
  useApprovalCardEnd(id, ended);
  const endedRef = useRef(ended);
  endedRef.current = ended;
  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
    };
  }, []);
  const follow = (pending: Promise<DesktopBrowserLoginStatus> | undefined) => {
    setError('');
    setStatus({ state: 'open' });
    void Promise.resolve(pending).then(
      (next) => {
        if (!mounted.current) return;
        if (next?.state && next.state !== 'unavailable' && !endedRef.current) {
          loginStatuses.set(id, next);
          noteApprovalOwner(id, ownerSessionId);
        }
        if (!next || next.state === 'unavailable') {
          setStatus({ state: 'idle' });
          setError(t('The sign-in window could not open.'));
          return;
        }
        setStatus(next);
      },
      (reason) => {
        if (!mounted.current) return;
        setStatus({ state: 'idle' });
        setError({ summary: t('The sign-in window could not open.'), error: reason });
      }
    );
  };
  // A remounted card picks its window up again where it is.
  // biome-ignore lint/correctness/useExhaustiveDependencies: asks once per takeover
  useEffect(() => {
    if (!local || !api?.browserLoginStatus) return;
    void api.browserLoginStatus(sessionId, id).then((current) => {
      if (!mounted.current || !current || current.state === 'unavailable') return;
      if (current.state === 'open') follow(api.browserLoginOpen?.(sessionId, id));
      else setStatus(current);
    });
  }, [local, sessionId, id]);

  const state = status.state;
  const choosing = local && !settled && (state === 'idle' || state === 'closed') && accounts.length > 0;
  const { rows, title } = loginCardView({ local, choosing, settled, status, picked, controlReady, site });
  const done = local && (state === 'done' || Boolean(settled?.approved));
  const closable = local && !done && state !== 'open';

  const settle = (decision: ToolApprovalDecision) =>
    resolve(decision).then(
      (accepted) => {
        if (typeof accepted === 'boolean') {
          releaseApprovalCardState(id);
          if (mounted.current) setDecided(true);
          return;
        }
        if (!mounted.current) return;
        setResolving(false);
        setError(t('This decision could not be saved. Please try again.'));
      },
      (reason) => {
        if (!mounted.current) return;
        setResolving(false);
        setError(
          t('This decision could not be saved: {{detail}}', {
            detail: reason instanceof Error ? reason.message : String(reason || ''),
          })
        );
      }
    );
  const activate = (row: LoginRow) => {
    if (row.disabled || resolving || settled) return;
    noteApprovalDecision();
    if (row.action === 'open') {
      follow(api?.browserLoginOpen?.(sessionId, id));
      return;
    }
    if (row.action === 'reimport') {
      requestBrowserImport(browserSessionId);
      return;
    }
    setResolving(true);
    setError('');
    if (row.action === 'fill') {
      const refused = (pageChanged: boolean) => {
        if (!mounted.current) return;
        setResolving(false);
        setError(
          pageChanged
            ? t('The sign-in page changed, so the saved login was not filled.')
            : t('The saved login could not be filled on this page.')
        );
      };
      void Promise.resolve(api?.browserCredentialFill?.(sessionId, picked, model.fillId)).then(
        (filled) => {
          if (filled?.passwordFilled) return void settle({ approved: true, response: 'done', reason: 'saved_login' });
          // A two-step sign-in's username step: the username is in, the
          // takeover stays open for the user to advance and pick the login again.
          if (filled?.usernameFilled) return void (mounted.current && setResolving(false));
          refused(filled?.reason === 'page-changed');
        },
        () => refused(false)
      );
      return;
    }
    void settle({ approved: false });
  };
  const decideLater = () => {
    laterIds.add(id);
    noteApprovalOwner(id, ownerSessionId);
    setLater(true);
  };
  if (later && closable) {
    const reopen = () => {
      laterIds.delete(id);
      setLater(false);
    };
    return <ApprovalPendingChip label={title} agentMode={agentMode} onOpen={reopen} />;
  }
  // Cancel on the left, the step forward (fill, sign in, import) as the primary.
  const buttons: ApprovalButton[] = [...rows].reverse().map((row) => ({
    label: row.label,
    tone: row === rows[0] && row.action !== 'cancel' ? 'primary' : undefined,
    disabled: row.disabled,
    onClick: () => activate(row),
  }));
  const radioName = `approval-account-${id}`;
  const preview = choosing ? (
    <>
      <div className="approval-accounts" role="radiogroup" aria-label={t('Saved logins')}>
        {[...accounts, { id: '', label: t('Use another account') }].map((account) => (
          <label
            key={account.id || 'other'}
            className="approval-account"
            data-selected={picked === account.id || undefined}
          >
            <input
              type="radio"
              name={radioName}
              value={account.id}
              checked={picked === account.id}
              disabled={resolving}
              onChange={() => setPicked(account.id)}
            />
            <span className="approval-account-label">{account.label}</span>
          </label>
        ))}
      </div>
      <small className="approval-lock-line">{t('The agent never sees the password.')}</small>
    </>
  ) : undefined;
  return (
    <ApprovalPrompt
      title={title}
      faceAgentId={faceAgentId}
      tone={done ? 'done' : 'need'}
      requester=""
      target={owner}
      preview={preview}
      buttons={buttons}
      focus="primary"
      enterAllows
      onClose={closable ? decideLater : undefined}
      status={done ? site : undefined}
      error={error}
      busy={resolving}
      kind="login"
      agentMode={agentMode}
      data={{ 'data-login': local ? state : 'remote' }}
    >
      {!local && !settled && <ProgressSpinner size={14} aria-hidden="true" />}
    </ApprovalPrompt>
  );
}
