import { Fragment, type KeyboardEvent, type ReactNode, type Ref, useRef, useState } from 'react';

import type { permissionChoices } from '../../shared/approval-enter-rule';
import type { ToolApprovalDecision } from '../../shared/contract';
import { SECRET_SAVE_SUFFIX, SECRET_USERNAME_SUFFIX } from '../../shared/secret-slots';
import {
  APPROVAL_TEXT_MAX_CHARS,
  amountText,
  type approvalCardModel,
  type CardRow,
  mailAccountNote,
  sizeText,
} from '../approval-card-model';
import { type ApprovalButton, ApprovalPreviewRow, noteApprovalDecision } from '../approval-prompt';
import type { ScreenNotice } from '../ErrorNotice';
import { t } from '../i18n';
import { useRemoteHostImageUrl } from '../local-image-preview';
import type { PixelIconName } from '../pixel-icon';
import { isRemoteHostRenderer } from '../remote-ui-projection';
import { asRecord } from '../text-format';
import { type ApprovalCardProps, releaseApprovalCardState, useApprovalCardEnd } from './state';

function localPreviewUrl(path: unknown): string {
  const value = String(path || '').replace(/\\/g, '/');
  return value ? `file:///${encodeURI(value).replace(/^\/+/, '')}` : '';
}

// Desktop shows the host file directly; a paired browser has no access to the
// host disk, so it reads the image through the remote preview lane instead.
function ApprovalPreviewImage({ path, alt }: { path: unknown; alt: string }) {
  const remoteUrl = useRemoteHostImageUrl(String(path || ''));
  const src = isRemoteHostRenderer() ? remoteUrl : localPreviewUrl(path);
  return <img src={src || undefined} alt={alt} />;
}

/** The preview row's pixel icon for an action kind. */
export function actionIcon(action: string, outbound: boolean): PixelIconName {
  if (['email', 'message', 'trash'].includes(action)) return 'mail';
  if (action === 'payment') return 'card';
  if (action === 'delete') return 'alert';
  return outbound && action !== 'form' ? 'globe' : 'form';
}

type ApprovalModel = ReturnType<typeof approvalCardModel>;

/** The settled line once another device answered; undefined while unanswered. */
export function approvalSettledStatus(
  kind: ApprovalModel['kind'],
  settled: ApprovalCardProps['settled']
): string | undefined {
  if (!settled) return undefined;
  const device = settled.device;
  if (kind === 'takeover') {
    return settled.approved ? t('Done on {{device}}', { device }) : t('Cancelled on {{device}}', { device });
  }
  return settled.approved ? t('Allowed from {{device}}', { device }) : t('Denied from {{device}}', { device });
}

/** What the action is about: a payment's amount, a deletion's size, the mails
 *  a trash moves, an email's fields, else the target; null when none applies. */
export function approvalActionBody(model: ApprovalModel, icon: ReactNode): ReactNode {
  if (model.action === 'payment') {
    return (
      <div className="approval-amount">
        <b>{amountText(model.details)}</b>
        <small>{[model.target, model.details.currency, model.details.recurrence].filter(Boolean).join(' · ')}</small>
      </div>
    );
  }
  if (model.action === 'delete') {
    return (
      <div className="approval-amount">
        <b>
          {[t('{{n}} items', { n: model.details.count || '1' }), sizeText(model.details.size)]
            .filter(Boolean)
            .join(' · ')}
        </b>
        <small>{[model.target, t('Skips the trash and cannot be undone')].filter(Boolean).join(' · ')}</small>
      </div>
    );
  }
  if (model.action === 'trash' && model.details.messages) {
    return (
      <>
        {model.details.messages.split('\n').map((line) => (
          <ApprovalPreviewRow key={line} icon={icon} main={line} />
        ))}
        {model.details.more && (
          <small className="approval-preview-more">{t('and {{n}} more', { n: model.details.more })}</small>
        )}
        {model.account && (
          <small className="approval-preview-more">{t('Mail in {{account}}', { account: model.account })}</small>
        )}
      </>
    );
  }
  if (model.action === 'email') {
    return (
      <>
        <ApprovalPreviewRow
          icon={icon}
          main={model.details.to || model.target}
          sub={model.account ? t('Sent as {{account}}', { account: model.account }) : undefined}
        />
        <dl className="approval-fields">
          {(
            [
              [t('To'), model.details.to],
              [t('Cc'), model.details.cc],
              [t('Bcc'), model.details.bcc],
              [t('Subject'), model.details.subject],
            ] as const
          )
            .filter(([, value]) => value)
            .map(([label, value]) => (
              <div key={label}>
                <dt>{label}</dt>
                <dd>{value}</dd>
              </div>
            ))}
        </dl>
      </>
    );
  }
  if (model.target) {
    return <ApprovalPreviewRow icon={icon} main={model.target} sub={mailAccountNote(model.action, model.account)} />;
  }
  return null;
}

/** The editable text an outbound action sends, with the way back to the original. */
export function ApprovalTextEditor({
  text,
  payload,
  disabled,
  truncated = false,
  originalLength = 0,
  onChange,
}: {
  text: string;
  payload: string;
  disabled: boolean;
  truncated?: boolean;
  originalLength?: number;
  onChange(text: string): void;
}) {
  const edited = text !== payload;
  const atLimit = text.length >= APPROVAL_TEXT_MAX_CHARS;
  const showTruncated = (!edited && truncated && originalLength > text.length) || atLimit;
  return (
    <div className="approval-edit" data-edited={edited || undefined}>
      <textarea
        value={text}
        maxLength={APPROVAL_TEXT_MAX_CHARS}
        rows={2}
        disabled={disabled}
        aria-label={t('Text to send, editable')}
        spellCheck={false}
        onChange={(event) => onChange(event.target.value)}
      />
      <div className="approval-edit-row">
        <span className="approval-hint">
          {edited ? t('Edited · the edited text is sent') : t('Click the text to edit it')}
        </span>
        {edited && (
          <button type="button" className="approval-link" disabled={disabled} onClick={() => onChange(payload)}>
            {t('Back to original')}
          </button>
        )}
      </div>
      {showTruncated && (
        <small className="approval-truncation-notice" data-truncation-notice="true" role="status">
          {!edited && truncated && originalLength > text.length
            ? t('Showing {{shown}} of {{total}} characters (truncated)', {
                shown: text.length,
                total: originalLength,
              })
            : t('Truncated at {{max}} characters', { max: APPROVAL_TEXT_MAX_CHARS })}
        </small>
      )}
    </div>
  );
}

/** An office transaction's fields (document, transaction, change counts,
 *  preview output, visual diff) and up to four preview pages. */
export function OfficeApprovalDetails({ args }: { args: Record<string, unknown> | null | undefined }) {
  const transaction = asRecord(args?.transaction);
  const diff = asRecord(transaction?.diff);
  const summary = asRecord(diff?.summary);
  const preview = asRecord(args?.preview);
  const visualDiff = asRecord(preview?.visualDiff);
  const previewImages = [
    ...(Array.isArray(preview?.images) ? preview.images : []),
    ...(Array.isArray(visualDiff?.images) ? visualDiff.images : []),
  ]
    .map(asRecord)
    .filter((image): image is Record<string, unknown> => Boolean(image?.path))
    .slice(0, 4);
  return (
    <>
      <dl className="approval-fields">
        {Boolean(args?.document) && (
          <div>
            <dt>{t('Document')}</dt>
            <dd>
              <code>{String(args?.document)}</code>
            </dd>
          </div>
        )}
        {Boolean(transaction?.id) && (
          <div>
            <dt>{t('Transaction')}</dt>
            <dd>
              <code>{String(transaction?.id)}</code>
            </dd>
          </div>
        )}
        {summary && (
          <div>
            <dt>{t('Changes')}</dt>
            <dd>
              {t('{{total}} paths · +{{added}} −{{removed}} ~{{modified}}', {
                total: Number(summary.total || 0),
                added: Number(summary.added || 0),
                removed: Number(summary.removed || 0),
                modified: Number(summary.modified || 0),
              })}
            </dd>
          </div>
        )}
        {Boolean(preview?.output) && (
          <div>
            <dt>{t('Preview')}</dt>
            <dd>
              <code>{String(preview?.output)}</code>
            </dd>
          </div>
        )}
        {visualDiff?.available === true && (
          <div>
            <dt>{t('Visual diff')}</dt>
            <dd>{t('{{percent}}% changed pixels', { percent: Number(visualDiff.changedPercent || 0) })}</dd>
          </div>
        )}
      </dl>
      {previewImages.length > 0 && (
        // biome-ignore lint/a11y/useAriaPropsSupportedByRole: the preview strip is a plain container labelled for assistive tech
        <div className="office-approval-preview" aria-label={t('Document preview')}>
          {previewImages.map((image, index) => (
            // biome-ignore lint/suspicious/noArrayIndexKey: preview pages are positional and never reorder
            <figure key={`${String(image.path)}:${index}`}>
              <ApprovalPreviewImage
                path={image.path}
                alt={
                  image.kind === 'visual-diff'
                    ? t('Visual diff page {{page}}', { page: Number(image.page || index + 1) })
                    : t('Preview page {{page}}', { page: Number(image.page || index + 1) })
                }
              />
              <figcaption>{image.kind === 'visual-diff' ? t('Visual diff') : t('Preview')}</figcaption>
            </figure>
          ))}
        </div>
      )}
    </>
  );
}

export function SecretFields({
  form,
  length,
  filled,
  save,
  disabled,
  secretRef,
  usernameRef,
  onFilled,
  onSave,
  onSubmit,
}: {
  form: string;
  length: number;
  /** How many code characters are typed (a count, no characters). */
  filled: number;
  /** `null` while the save default is unknown: no box is offered. */
  save: boolean | null;
  disabled: boolean;
  secretRef: Ref<HTMLInputElement>;
  usernameRef: Ref<HTMLInputElement>;
  onFilled(count: number): void;
  onSave(value: boolean): void;
  /** Enter what the fields hold (read from them by the card). */
  onSubmit(): void;
}) {
  const submitOnEnter = (event: KeyboardEvent<HTMLInputElement>) => {
    if (event.key !== 'Enter' || event.nativeEvent.isComposing) return;
    event.preventDefault();
    onSubmit();
  };
  const lock = <small className="approval-lock-line">{t('The agent never sees this.')}</small>;
  if (form === 'otp') {
    // Typing or a paste: the field keeps only the code's characters, the
    // boxes learn how many, and a full code is entered at once.
    const accept = (field: HTMLInputElement) => {
      const code = field.value.replace(/[^0-9A-Za-z]/g, '').slice(0, length);
      if (code !== field.value) field.value = code;
      onFilled(code.length);
      if (code.length === length) onSubmit();
    };
    const current = Math.min(filled, length - 1);
    return (
      <>
        <label className="approval-otp" data-long={length > 6 || undefined}>
          <input
            ref={secretRef}
            className="approval-otp-input"
            type="text"
            inputMode="numeric"
            autoComplete="one-time-code"
            maxLength={length * 2}
            disabled={disabled}
            aria-label={t('Verification code')}
            spellCheck={false}
            onInput={(event) => accept(event.currentTarget)}
            onKeyDown={submitOnEnter}
          />
          {Array.from({ length }, (_, index) => (
            // biome-ignore lint/suspicious/noArrayIndexKey: one box per position
            <Fragment key={index}>
              {index === Math.ceil(length / 2) && <span className="approval-otp-sep" aria-hidden="true" />}
              <span
                className="approval-otp-box"
                data-filled={index < filled || undefined}
                data-current={index === current || undefined}
                aria-hidden="true"
              />
            </Fragment>
          ))}
        </label>
        {lock}
      </>
    );
  }
  const password = (
    <input
      ref={secretRef}
      className="approval-secret"
      type="password"
      maxLength={4_096}
      disabled={disabled}
      aria-label={form === 'login' ? t('Password') : t('Secret value')}
      autoComplete="off"
      spellCheck={false}
      onKeyDown={submitOnEnter}
    />
  );
  if (form !== 'login') {
    return (
      <>
        {password}
        {lock}
      </>
    );
  }
  return (
    <>
      <label className="approval-field">
        <span className="approval-field-label">{t('Username')}</span>
        <input
          ref={usernameRef}
          className="approval-secret"
          type="text"
          maxLength={4_096}
          disabled={disabled}
          autoComplete="off"
          spellCheck={false}
          onKeyDown={submitOnEnter}
        />
      </label>
      {/* biome-ignore lint/a11y/noLabelWithoutControl: `password` is the password input, built above */}
      <label className="approval-field">
        <span className="approval-field-label">{t('Password')}</span>
        {password}
      </label>
      {save !== null && (
        <label className="approval-check">
          <input
            type="checkbox"
            checked={save}
            disabled={disabled}
            onChange={(event) => onSave(event.target.checked)}
          />
          <span>{t("Save as this site's login")}</span>
        </label>
      )}
      {lock}
    </>
  );
}

/** The card's buttons in reading order: the full-width rows, deny, at most one
 *  persistent choice, then the allow button. Destructive actions never get
 *  primary emphasis or persistent allow choices. */
export function cardButtons(
  rows: CardRow[],
  {
    clickOnly,
    destructive = false,
    permission,
    activate,
  }: {
    clickOnly: boolean;
    destructive?: boolean;
    permission: ReturnType<typeof permissionChoices>;
    activate: (row: CardRow) => void;
  }
): { buttons: ApprovalButton[]; denyDecision: CardRow['decision'] | undefined } {
  const denyRow = rows.find(
    (row) =>
      typeof row.decision === 'object' &&
      row.decision.approved === false &&
      (!row.decision.response || (row.decision.response === 'skip' && !row.decision.reason))
  );
  const [primary, ...others] = rows;
  const isAlways = (row: CardRow) => {
    const decision = typeof row.decision === 'object' ? row.decision : null;
    return (
      decision?.remember === 'agent' ||
      decision?.remember === 'always' ||
      decision?.remember === 'session' ||
      (Boolean(decision?.scope) && decision?.scope === permission.always?.id)
    );
  };
  const toButton = (row: CardRow, tone?: ApprovalButton['tone']): ApprovalButton => ({
    label: row.label,
    tone,
    disabled: row.disabled,
    hint: row.desc,
    always: isAlways(row) || undefined,
    onClick: () => activate(row),
  });
  const denyButton = denyRow && denyRow !== primary ? [{ ...toButton(denyRow), deny: true }] : [];
  // Destructive actions must never be visually highlighted as primary;
  // use the uniform solid-red danger tone (still click-only and not initial focus).
  const primaryTone: ApprovalButton['tone'] = destructive ? 'danger' : 'primary';
  const primaryButton: ApprovalButton =
    clickOnly || destructive
      ? { ...toButton(primary, primaryTone), hint: t('Allowing takes a click; Enter does not allow.') }
      : toButton(primary, primaryTone);
  const ownRow = (row: CardRow) => row.decision === 'open' || row.decision === 'reimport';
  const rowButtons = ['open', 'reimport'].flatMap((decision) =>
    others.filter((row) => row.decision === decision).map((row) => ({ ...toButton(row), wide: true }))
  );
  // Present at most ONE persistent allow option (and zero for destructive actions).
  let persistentBudget = destructive || isAlways(primary) ? 0 : 1;
  const choices: ApprovalButton[] = [];
  for (const row of others) {
    if (row === denyRow || ownRow(row)) continue;
    if (isAlways(row)) {
      if (persistentBudget <= 0) continue;
      persistentBudget -= 1;
    }
    choices.push(toButton(row));
  }
  const buttons: ApprovalButton[] = [...rowButtons, ...denyButton, ...choices, primaryButton];
  return { buttons, denyDecision: denyRow?.decision };
}

/** The card's one decision path: a decision in flight blocks the next, an
 *  unconfirmed refusal is retryable, and a failure is worded for the card. */
export function useApprovalDecision(
  id: string,
  resolve: ApprovalCardProps['resolve'],
  settled: ApprovalCardProps['settled']
) {
  const [resolving, setResolving] = useState(false);
  const [decided, setDecided] = useState(false);
  useApprovalCardEnd(id, Boolean(settled) || decided);
  const [error, setError] = useState<ScreenNotice>('');
  const resolvingRef = useRef(false);
  const decide = async (decision: ToolApprovalDecision) => {
    if (resolvingRef.current || settled) return;
    resolvingRef.current = true;
    noteApprovalDecision();
    setError('');
    setResolving(true);
    try {
      const accepted = await resolve(decision);
      // Recorded, or confirmed decided elsewhere: the buttons stay disabled
      // until the request leaves the snapshot. An unconfirmed refusal is retryable.
      if (accepted === 'unconfirmed') {
        resolvingRef.current = false;
        setResolving(false);
        return;
      }
      if (typeof accepted === 'boolean') {
        releaseApprovalCardState(id);
        setDecided(true);
        return;
      }
      setError(t('This decision could not be saved. Please try again.'));
    } catch (reason) {
      const detail = reason instanceof Error ? reason.message : String(reason || '');
      setError(
        detail
          ? t('This decision could not be saved: {{detail}}', { detail })
          : t('This decision could not be saved. Please try again.')
      );
    }
    resolvingRef.current = false;
    setResolving(false);
  };
  return { decide, decided, resolving, resolvingRef, error, setError };
}

export async function provideSecret(
  secretId: string,
  value: string,
  username: string,
  save: boolean
): Promise<boolean> {
  const provide = window.easyhubDesktop?.provideSecretInput;
  try {
    if (username) await provide?.(`${secretId}${SECRET_USERNAME_SUFFIX}`, username);
    if (save) await provide?.(`${secretId}${SECRET_SAVE_SUFFIX}`, '1');
    return (await provide?.(secretId, value)) === true;
  } catch {
    return false;
  }
}
