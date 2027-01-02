import { useContext, useEffect, useLayoutEffect, useRef, useState } from 'react';

import { approvalAllowIsPointerOnly, type PermissionScope, permissionChoices } from '../shared/approval-enter-rule';
import { BrowserLoginCard } from './approval-card/browser-login-card';
import {
  ApprovalTextEditor,
  actionIcon,
  approvalActionBody,
  approvalSettledStatus,
  cardButtons,
  OfficeApprovalDetails,
  provideSecret,
  SecretFields,
  useApprovalDecision,
} from './approval-card/details';
import {
  type ApprovalCardProps,
  approvalHandoffTarget,
  desktopApi,
  useControlReady,
  useHandoffChip,
  useHeldSettledKey,
  useOwnerChip,
  useRequester,
  useSaveChatLogins,
} from './approval-card/state';
import {
  actionQuestion,
  approvalCardModel,
  approvalCardRows,
  approvalChainLabel,
  approvalDeadline,
  type CardRow,
  connectorChangeText,
  connectorServiceLabel,
} from './approval-card-model';
import { ApprovalPrompt, clock } from './approval-prompt';
import { browserPageRequestsAvailable, requestBrowserImport, revealBrowserPane } from './browser-page-request';
import { showBrowserPage } from './browser-page-view';
import { holdBrowserTakeover } from './browser-takeover-input';
import { useConversationReleaseHold } from './conversation-release';
import type { Approval } from './desktop-types';
import { t } from './i18n';
import { MarkdownSessionContext } from './MarkdownLink';
import { isMobileRemoteSurface } from './mobile-surface';
import { ownedFocus } from './own-scroll-writes';
import { PixelIcon } from './pixel-icon';
import { openRemoteScreen, remoteScreenAvailable } from './remote-screen-request';
import { useSessionTitle } from './session-glance-store';
import { useSurfaceActive } from './surface-activity';
import { asRecord } from './text-format';

export { ApprovalPendingChip } from './approval-card/browser-login-card';
export {
  approvalRecordLabel,
  publishHeldSettlements,
  releaseApprovalCardState,
  releaseApprovalSessionState,
  retainHeldSettlements,
  useRequester,
} from './approval-card/state';
export {
  actionLabel,
  actionQuestion,
  alwaysAllowScope,
  approvalCardModel,
  approvalCardRows,
  approvalChainLabel,
  approvalReasonText,
  connectorToolLabel,
  isDestructiveApproval,
  sessionAllowScope,
} from './approval-card-model';

/** The pending human decision of the session, in QuestionCard's place. A
 *  login takeover is the sign-in card; everything else the approval card. */
export function ApprovalCard(props: ApprovalCardProps) {
  const login = approvalCardModel(props.approval).login;
  return login ? <BrowserLoginCard {...props} site={login.site} /> : <ToolApprovalCard {...props} />;
}

function ToolApprovalCard({
  approval,
  resolve,
  agentMode = false,
  settled = null,
  meta,
  queue,
  hostSessionId = '',
}: ApprovalCardProps) {
  const id = String(approval.id ?? '');
  const model = approvalCardModel(approval);
  // The transcript's session: its pane takes the Chrome import ('' off-transcript).
  const browserSessionId = useContext(MarkdownSessionContext);
  // A session this chat handed work to asks as it does in its own pane (a
  // bot's chat names its bot, a task session is the Lead's), not as this chat.
  const handoff = approvalHandoffTarget(approval, hostSessionId);
  const { agentName, headAgent, faceAgentId } = useRequester(approval, handoff ? Boolean(handoff.agentId) : agentMode);
  const handoffChip = useHandoffChip(handoff);
  const args = asRecord(approval.args);
  const action = String(args?.action || '').toLowerCase();
  let officeLabel = t('Discard recovery');
  if (action === 'commit') officeLabel = t('Commit changes');
  else if (action === 'rollback') officeLabel = t('Roll back');
  const takeoverSessionId = String(approval.sessionId || browserSessionId || '');
  const { decide, decided, resolving, resolvingRef, error, setError } = useApprovalDecision(id, resolve, settled);
  const controlReady = useControlReady(id, takeoverSessionId, model.kind === 'takeover' && !settled && !decided);
  // The page's owner and the conversation whose panel shows it (they differ
  // when this chat shows a sub-session's takeover).
  const pageViewer = hostSessionId || browserSessionId || takeoverSessionId;
  const pageOwnerTitle = useSessionTitle(
    takeoverSessionId !== pageViewer ? takeoverSessionId : '',
    t('Another session')
  );
  const browserTakeover = model.kind === 'takeover' && model.surface === 'browser' && !settled;
  // While it waits, a phone tap on the streamed page raises the soft keyboard.
  const takeoverTab = model.takeoverTarget?.tab ?? '';
  useEffect(
    () => (browserTakeover && takeoverSessionId ? holdBrowserTakeover(takeoverSessionId, takeoverTab) : undefined),
    [browserTakeover, takeoverSessionId, takeoverTab]
  );
  const openPage = Boolean(pageViewer && browserPageRequestsAvailable());
  const openScreen = remoteScreenAvailable(desktopApi(), isMobileRemoteSurface());
  const [text, setText] = useState(model.payload);
  const [ownWords, setOwnWords] = useState('');
  // A secret is never React state: the inputs hold it until submit reads them.
  const secretRef = useRef<HTMLInputElement | null>(null);
  const usernameRef = useRef<HTMLInputElement | null>(null);
  const inlineSecretRef = useRef<HTMLInputElement | null>(null);
  const inlineSecretPendingRef = useRef(false);
  const [inlineSecretPending, setInlineSecretPending] = useState(false);
  const clearInlineSecret = () => {
    if (inlineSecretRef.current) inlineSecretRef.current.value = '';
  };
  useEffect(
    () => () => {
      if (inlineSecretRef.current) inlineSecretRef.current.value = '';
      if (secretRef.current) secretRef.current.value = '';
      if (usernameRef.current) usernameRef.current.value = '';
    },
    []
  );
  const [codeFilled, setCodeFilled] = useState(0);
  const saveDefault = useSaveChatLogins(model.secretForm === 'login');
  const [saveLogin, setSaveLogin] = useState<boolean | null>(null);
  const edited = model.editable.length > 0 && text !== model.payload;
  // Changed text, own words, or a partly filled sign-in form not sent yet keeps the
  // conversation; a field's value is only tested for emptiness, never kept.
  useConversationReleaseHold(
    () =>
      !settled &&
      (edited ||
        ownWords.trim().length > 0 ||
        codeFilled > 0 ||
        Boolean(secretRef.current?.value || usernameRef.current?.value || inlineSecretRef.current?.value))
  );
  // The desktop API supplies this method locally and over SSH; the paired API omits it.
  const secretEntry = typeof window !== 'undefined' && typeof window.easyhubDesktop?.provideSecretInput === 'function';
  const owner = useOwnerChip(approval, hostSessionId, approvalChainLabel(approval.chain));
  const handsOver = model.kind === 'secret' || model.kind === 'takeover';
  const rows = approvalCardRows(model, {
    agentName,
    officeLabel,
    reimport: Boolean(browserSessionId && window.easyhubDesktop?.browserProfileImportSources),
    controlReady,
    secretEntry,
    openPage,
    openScreen,
  });
  const disabled = resolving || inlineSecretPending || Boolean(settled);

  const openTakeoverPage = async () => {
    setError('');
    if (model.surface === 'computer') return openRemoteScreen();
    const tabId = model.takeoverTarget?.tab ?? '';
    if (!tabId) return revealBrowserPane(pageViewer);
    const shown = await showBrowserPage({
      viewer: pageViewer,
      owner: takeoverSessionId,
      ownerName: pageOwnerTitle,
      tabId,
    });
    if (shown.status === 'gone') setError(t('This tab is no longer open'));
    else if (shown.status === 'failed') setError({ error: shown.message });
  };

  const activate = (row: CardRow) => {
    if (row.disabled) return;
    if (row.decision === 'reimport') {
      requestBrowserImport(browserSessionId);
      return;
    }
    if (row.decision === 'open') {
      void openTakeoverPage();
      return;
    }
    if (row.decision === 'secret') {
      if (resolvingRef.current) return;
      // Read once, here, for the local IPC only; the fields are cleared at once.
      const field = secretRef.current;
      const value = field?.value ?? '';
      const otpShort = model.secretForm === 'otp' && value.length < model.secretLength;
      if (!field || !value || otpShort) return void ownedFocus(field);
      const login = model.secretForm === 'login';
      const name = login ? (usernameRef.current?.value ?? '').trim() : '';
      const save = login && name !== '' && (saveLogin ?? saveDefault) === true;
      field.value = '';
      if (usernameRef.current) usernameRef.current.value = '';
      setCodeFilled(0);
      void provideSecret(model.secretId, value, login ? name : '', save).then((held) => {
        if (held) return void decide({ approved: true, response: 'provide-secret' });
        setError(t('This PC could not take the value. Please try again.'));
      });
      return;
    }
    const decision = row.decision;
    const trimmedWords = ownWords.trim();
    const baseDecision =
      row.edits && edited
        ? { ...decision, response: 'edit-and-approve' as const, editedArgs: { [model.editable[0]]: text } }
        : decision;
    const withWords = trimmedWords && !baseDecision.reason ? { ...baseDecision, reason: trimmedWords } : baseDecision;
    const inlineToken = inlineSecretRef.current?.value ?? '';
    if (inlineToken && model.inlineSecret && secretEntry && decision.approved) {
      if (resolvingRef.current || inlineSecretPendingRef.current) return;
      inlineSecretPendingRef.current = true;
      setInlineSecretPending(true);
      const secretRequestId = model.inlineSecret.requestId;
      void provideSecret(secretRequestId, inlineToken, '', false)
        .then(
          (held) => {
            if (!held) {
              setError(t('This PC could not take the value. Please try again.'));
              return;
            }
            clearInlineSecret();
            void decide(withWords);
          },
          (reason) => {
            setError(reason instanceof Error ? reason.message : String(reason || t('Could not provide secret token.')));
          }
        )
        .finally(() => {
          inlineSecretPendingRef.current = false;
          setInlineSecretPending(false);
        });
      return;
    }
    if (!decision.approved) clearInlineSecret();
    void decide(withWords);
  };

  const destructive = model.destructive;
  const clickOnly = approvalAllowIsPointerOnly(approval) || destructive;
  const permission = permissionChoices(model.kind === 'permission' ? model.scopes : []);
  const { buttons, denyDecision } = cardButtons(rows, { clickOnly, destructive, permission, activate });
  let onDeny: ((reason: string) => void) | undefined;
  if (denyDecision && typeof denyDecision === 'object') {
    onDeny = (reason) => {
      clearInlineSecret();
      const effectiveReason = reason || ownWords.trim();
      void decide(effectiveReason ? { ...denyDecision, reason: effectiveReason } : denyDecision);
    };
  }
  const status = approvalSettledStatus(model.kind, settled);
  // The friendly service name; the raw tool id stays as its tooltip.
  let rawTool = model.tool || (model.kind === 'outbound' ? String(approval.name || '') : '');
  if (model.connector) rawTool = `mcp__${model.connector.server}__${model.connector.tool}`;
  const service = model.agentLabel || connectorServiceLabel(rawTool) || rawTool;
  const ownSession = String(approval.sessionId || '');
  const surface = String(approval.surfaceSessionId || '');
  const sessionLink =
    !handsOver && ownSession && surface && ownSession !== surface && ownSession !== hostSessionId
      ? { sessionId: ownSession, label: t('Open session'), handoff: Boolean(handoff) }
      : null;
  // Who asks next to the amber target chip; a bot's chat is named once, by its chip.
  let requester = headAgent;
  if (handoff) requester = handoff.agentId ? '' : headAgent || agentName;
  // A secret or takeover card names only the asking session, and only where
  // that is another conversation than the one showing it.
  if (handsOver) requester = '';
  const icon = <PixelIcon name={actionIcon(model.action, model.kind === 'outbound')} />;

  const body = approvalActionBody(model, icon);
  const editor = model.editable.length > 0 && (
    <ApprovalTextEditor
      text={text}
      payload={model.payload}
      disabled={disabled}
      truncated={model.payloadTruncated}
      originalLength={model.payloadOriginalLength}
      onChange={setText}
    />
  );
  const office = model.office && <OfficeApprovalDetails args={args} />;
  const cardText = model.connector ? connectorChangeText(agentName, model.connector) : model.text;
  const ownText = model.kind !== 'outbound' && !(model.kind === 'secret' && !secretEntry) && cardText;
  const showOwnWords = model.allowFreeText && !settled;
  const showInlineSecret = Boolean(model.inlineSecret && secretEntry && !settled);
  const previewNode =
    body ||
    editor ||
    office ||
    ownText ||
    model.requestAccount ||
    model.detail ||
    showOwnWords ||
    showInlineSecret ||
    (model.kind === 'secret' && secretEntry) ? (
      <>
        {ownText && (
          <p className="approval-text" data-centered={model.kind === 'permission' || undefined}>
            {cardText}
          </p>
        )}
        {model.kind === 'permission' &&
          [
            [t('Always allow'), permission.always],
            [t('Allow just once'), permission.once],
          ].map(([label, scope]) => {
            const shown = scope as PermissionScope | undefined;
            if (!shown || shown.label === shown.id) return null;
            return (
              <small key={String(label)} className="approval-preview-more" data-centered>
                {String(label)} · {shown.label}
              </small>
            );
          })}
        {body}
        {editor}
        {model.requestAccount && (
          <p className="approval-text">
            {t('Account')}: {model.requestAccount}
          </p>
        )}
        {model.detail && (
          <>
            <pre className="approval-detail">{model.detail}</pre>
            {model.detailTruncated && (
              <small className="approval-truncation-notice" data-truncation-notice="true" role="status">
                {t('Showing {{shown}} of {{total}} characters (truncated)', {
                  shown: model.detail.length,
                  total: model.detailOriginalLength,
                })}
              </small>
            )}
          </>
        )}
        {office}
        {showInlineSecret && model.inlineSecret && (
          <label className="approval-field approval-inline-secret">
            <span className="approval-field-label">{model.inlineSecret.label || t('Secret token')}</span>
            <input
              ref={inlineSecretRef}
              className="approval-secret"
              type="password"
              maxLength={4_096}
              disabled={disabled}
              placeholder={model.inlineSecret.placeholder || t('Paste secret token')}
              aria-label={model.inlineSecret.label || t('Secret token')}
              autoComplete="off"
              spellCheck={false}
              data-inline-secret-input="true"
            />
            <small className="approval-lock-line">{t('The agent never sees this.')}</small>
          </label>
        )}
        {showOwnWords && (
          <label className="approval-own-words">
            <input
              type="text"
              className="approval-own-words-input"
              value={ownWords}
              maxLength={4_000}
              disabled={disabled}
              placeholder={t('Reply in your own words (optional)')}
              aria-label={t('Reply in your own words (optional)')}
              autoComplete="off"
              spellCheck={false}
              data-approval-free-text="true"
              onChange={(event) => setOwnWords(event.target.value)}
            />
          </label>
        )}
        {model.kind === 'secret' && secretEntry && (
          <SecretFields
            form={model.secretForm}
            length={model.secretLength}
            filled={codeFilled}
            save={saveLogin ?? saveDefault}
            disabled={disabled}
            secretRef={secretRef}
            usernameRef={usernameRef}
            onFilled={setCodeFilled}
            onSave={setSaveLogin}
            onSubmit={() => activate(rows[0])}
          />
        )}
      </>
    ) : null;
  let title = model.kind === 'outbound' ? actionQuestion(model.action) : model.title;
  if (model.kind === 'secret' && !secretEntry) title = t('Enter it on your PC');
  return (
    <ApprovalPrompt
      title={title}
      faceAgentId={faceAgentId}
      tone="need"
      requester={requester}
      target={handsOver ? owner : handoffChip}
      deadline={model.kind === 'secret' ? approvalDeadline(approval) : undefined}
      service={handsOver ? undefined : service}
      serviceTitle={rawTool !== service ? rawTool : undefined}
      sessionLink={sessionLink}
      queue={queue}
      corner={meta}
      preview={previewNode}
      buttons={buttons}
      focus={clickOnly ? 'deny' : 'primary'}
      enterAllows={!clickOnly}
      onDeny={onDeny}
      status={status}
      error={error}
      busy={disabled}
      kind={model.kind}
      agentMode={agentMode}
      keyChips={model.kind !== 'takeover'}
    />
  );
}

function heldApproval(held: Record<string, unknown>): Approval {
  const action = String(held.action || '');
  const urlArgs = held.target ? { url: held.target } : {};
  return {
    id: String(held.id),
    name: String(held.tool || ''),
    kind: held.kind === 'outbound' ? 'outbound' : 'approval',
    reason: String(held.reason || ''),
    ...(held.account ? { account: String(held.account) } : {}),
    agentId: String(held.agentId || ''),
    remember: Array.isArray(held.remember) ? held.remember : ['once'],
    ...(held.kind === 'outbound'
      ? {
          outbound: {
            category: action,
            target: held.target,
            account: held.account,
            payload: held.payload || '',
            editable: held.editable || [],
            details: held.details || {},
          },
        }
      : { args: urlArgs }),
  };
}

/** A held request of an unattended run, in its owner's home thread: the same
 *  card with "<routine> 실행 · m:ss 남음" while it waits. */
export function HeldRequestCard({ held, sessionId }: { held: Record<string, unknown>; sessionId: string }) {
  const id = String(held.id || '');
  const settledKey = useHeldSettledKey(sessionId, id);
  const expiresAt = Number(held.expiresAt || 0);
  const [now, setNow] = useState(() => Date.now());
  // Settled while this card was showing: it stays a moment, disabled, saying who answered.
  const [shownSettled, setShownSettled] = useState<{ approved: boolean; device: string } | null>(null);
  const wasPending = useRef(!settledKey);
  const decidedHere = useRef(false);
  const pending = !settledKey && held.status === 'pending' && (!expiresAt || expiresAt > now);
  // An off-screen card (retained or parked conversation) does not tick; shown
  // again, it catches up at once.
  const surfaceActive = useSurfaceActive();
  useEffect(() => {
    if (!pending || !expiresAt || !surfaceActive) return;
    setNow(Date.now());
    const timer = window.setInterval(() => setNow(Date.now()), 1_000);
    return () => window.clearInterval(timer);
  }, [pending, expiresAt, surfaceActive]);
  useLayoutEffect(() => {
    if (!settledKey || !wasPending.current) return;
    wasPending.current = false;
    const [status, device] = settledKey.split('|');
    if (!device || decidedHere.current) return;
    setShownSettled({ approved: status === 'approved', device });
    const timer = window.setTimeout(() => setShownSettled(null), 4_000);
    return () => window.clearTimeout(timer);
  }, [settledKey]);
  if (!pending && !shownSettled) return null;
  const run = asRecord(held.run);
  const routine = String(run?.name || '') || (run?.kind === 'webhook' ? t('Webhook') : t('Schedule'));
  return (
    <ApprovalCard
      approval={heldApproval(held)}
      agentMode
      settled={shownSettled}
      meta={
        expiresAt
          ? t('{{routine}} run · {{left}} left', { routine, left: clock(expiresAt - now) })
          : t('{{routine}} run', { routine })
      }
      resolve={async (decision) => {
        decidedHere.current = true;
        const accepted = await window.easyhubDesktop.resolveToolApprovalForSession(sessionId, id, decision);
        if (accepted !== true) decidedHere.current = false;
        return accepted;
      }}
    />
  );
}
