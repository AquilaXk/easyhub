/** One-shot, target-bound approvals. Submitting, posting and uploading files
 * ask by default: a command that submits a form (`submit`, Enter), clicks a
 * target named as a send/post control, or is an `upload`.
 * EASYHUB_BROWSER_CONFIRM_ACTIONS names more actions to confirm;
 * EASYHUB_BROWSER_CONFIRM_SUBMIT=0 turns all of these defaults off (automation
 * harnesses). Each approval is a human confirmation that no page text or
 * agent-supplied field can mint.
 *
 * An approval waits until the person answers: only Deny, a cancelled command or
 * a closing window settle it sooner. Nothing about the time spent waiting makes
 * the answer stale; what does is the page — the document, its URL, the command
 * and (for an upload) the files and the receiving frame must be the ones that
 * were shown, or nothing is dispatched. */
import { BROWSER_ACTIONS } from '../../shared/desktop-runtime/runtime/browser-bridge/browser-action-contract.mjs';
import type { BrowserCommand } from './host-types';
import { describeBrowserTarget } from './target-resolve';
import { redactBrowserText } from './redaction';
import type { UserWait } from './user-wait';
import { realpath, stat } from 'node:fs/promises';
import { isAbsolute } from 'node:path';

/** Why a command asks. `submit` (form submit / Enter), `post` (a click on a
 *  send or post control) and `upload` (files handed to the page) are features
 *  a bot may be given a standing allow for; `confirm` is an action the operator
 *  named in EASYHUB_BROWSER_CONFIRM_ACTIONS, which always asks. */
export type BrowserApprovalKind = 'submit' | 'post' | 'upload' | 'confirm';

export interface BrowserApprovalRequest {
  action: string;
  url: string;
  sessionId: string;
  target: string;
  paths: string[];
  kinds: BrowserApprovalKind[];
  /** An upload's real files (name and size are read from the path). */
  files?: Array<{ path: string; size: number }>;
  /** The origin of the frame document that receives an upload's files, as
   *  resolved from the target before asking; '' when it could not be confirmed
   *  (no tuple origin, or no way to resolve it). */
  receiverOrigin?: string;
  /** The command belongs to a schedule or webhook run (runtime-set): its saved
   *  routine granted submits, posts and uploads, so only a bot's `block` or an
   *  operator `confirm` applies (approval-dialog.ts). */
  unattended?: boolean;
  /** The bot that owns that run, from the run's own record (runtime-set, never
   *  display metadata); '' when it could not be established — the run is then
   *  refused (approval-dialog.ts). */
  unattendedAgent?: string;
  /** Runtime-set life mark of the asking session (command `session_life`); a
   *  session allowance is made and honoured only under one, and ends when it changes. */
  sessionLife?: string;
  /** The page holds payment evidence (payment-evidence.ts): the step asks once,
   *  every time — no session or saved allow, and "Allow all actions" does not skip it. */
  payment?: boolean;
}

/** Where an upload's files would land: `key` is bound by the approval,
 *  `url` is the receiving frame document (see ref-upload.ts `receiver`). */
export interface UploadReceiverBinding {
  key: string;
  url: string;
}

/** What the agent is told when a person did not approve a step: the wording of
 *  every tool denial (loop/tool-helpers.mjs), with the person's note as the
 *  reason when they gave one. */
export function browserNotApproved(reason = ''): string {
  const why = reason.trim().replace(/[.\s]+$/, '');
  return `tool "browser" was not approved${why ? `: ${why}` : ''}. Do not retry it or reach the same result another way; report it.`;
}

const TARGET_CHANGED = 'Browser Use approval target changed; nothing was dispatched';

/** `scheme://host[:port]` of a URL; '' when it has no tuple origin. */
export function originOfUrl(url: string): string {
  try {
    const origin = new URL(url).origin;
    return origin === 'null' ? '' : origin;
  } catch {
    return '';
  }
}

/** Describe only actions and addresses, never form values or typed secrets. */
function describeApprovalTargets(command: BrowserCommand, fallback: string): string {
  const describe = (input: Pick<BrowserCommand, 'target' | 'ref' | 'snapshotId' | 'name'>) =>
    input.target
      ? describeBrowserTarget(input.target)
      : redactBrowserText(input.ref || input.snapshotId || input.name || fallback);
  let summary = describe(command);
  if (command.action === 'sequence' && command.steps?.length) {
    summary = command.steps
      .map(
        (step, index) =>
          `${index + 1}. ${redactBrowserText(step.action)}${step.submit ? ' (submit)' : ''}: ${describe(step)}`
      )
      .join('\n');
  } else if (command.action === 'fill' && command.fields?.length) {
    summary = command.fields.map((field, index) => `${index + 1}. fill: ${describe(field)}`).join('\n');
  }
  return command.submit ? `${summary}\nSubmit form` : summary;
}

/** Accessible names of payment or order confirmation controls (word match, any case). */
export const PAYMENT_ORDER_CONTROL_NAME =
  /\b(?:pay(?:\s+(?:now|with|by|total|amount|order)|\s*[$€£¥₩]\s*\d|\s+\d)?|place\s+(?:your\s+)?order|confirm\s+(?:and\s+pay|order|purchase|payment)|complete\s+(?:order|purchase|payment)|buy\s+now|checkout|check\s+out|submit\s+(?:order|payment)|authorize\s+payment|purchase\s+now|order\s+now)\b|(?:결제(?:하기|완료|진행)?|주문\s*(?:확정|완료|하기)|구매(?:하기|확정)|注文を確定|購入を確定|支払う|決済する|确认订单|立即支付|提交订单|确认支付)/i;

export function isPaymentOrderControlName(name: string): boolean {
  return PAYMENT_ORDER_CONTROL_NAME.test(String(name || ''));
}

type ApprovalStep = Pick<BrowserCommand, 'action' | 'submit' | 'key' | 'target' | 'ref'>;

type StepClassification = 'payment-button' | 'submit-candidate' | null;

function stepClassification(step: ApprovalStep, refName?: (ref: string) => string | undefined): StepClassification {
  if (step.action === 'click') {
    const label = String(step.target?.name || (step.ref ? refName?.(step.ref) : '') || '');
    if (isPaymentOrderControlName(label)) return 'payment-button';
  }
  if (step.submit === true) return 'submit-candidate';
  if (step.action === 'press' && String(step.key || '').toLowerCase() === 'enter') return 'submit-candidate';
  return null;
}

/** Classifies every step in `command` into payment/order button clicks vs
 *  form-submit candidates (which only ask when the page holds payment evidence). */
function classifyCommandSteps(
  command: BrowserCommand,
  refName?: (ref: string) => string | undefined
): { hasPaymentButton: boolean; hasSubmitCandidate: boolean; paymentKinds: Array<'submit' | 'post'> } {
  let hasPaymentButton = false;
  let hasSubmitCandidate = false;
  const paymentKinds = new Set<'submit' | 'post'>();
  for (const step of [command, ...(command.steps || [])]) {
    const cls = stepClassification(step as ApprovalStep, refName);
    if (cls === 'payment-button') {
      hasPaymentButton = true;
      paymentKinds.add('post');
    } else if (cls === 'submit-candidate') {
      hasSubmitCandidate = true;
      paymentKinds.add('submit');
    }
  }
  return { hasPaymentButton, hasSubmitCandidate, paymentKinds: [...paymentKinds] };
}

type UploadFileSnapshot = { path: string; size: number; mtimeMs: number };

async function snapshotUploadFiles(command: BrowserCommand): Promise<UploadFileSnapshot[]> {
  if (!command.paths?.length || command.paths.length > 10)
    throw new Error('upload requires 1–10 approved absolute file paths');
  const files: UploadFileSnapshot[] = [];
  for (const path of command.paths) {
    if (!isAbsolute(path)) throw new Error('upload approval requires absolute file paths');
    const canonical = await realpath(path);
    const info = await stat(canonical);
    if (!info.isFile()) throw new Error('upload approval requires regular files');
    files.push({ path: canonical, size: info.size, mtimeMs: info.mtimeMs });
  }
  command.paths = files.map((file) => file.path);
  return files;
}

async function assertUploadFilesUnchanged(files: UploadFileSnapshot[]): Promise<void> {
  for (const file of files) {
    const info = await stat(file.path);
    if (!info.isFile() || info.size !== file.size || info.mtimeMs !== file.mtimeMs) {
      throw new Error('approved upload file changed; nothing was dispatched');
    }
  }
}

export function createBrowserActionApproval(host: {
  ask(request: BrowserApprovalRequest, signal?: AbortSignal): Promise<boolean>;
  confirmActions?: string;
  denyActions?: string;
  /** Default true: payment/order confirmations and uploads ask. */
  confirmSubmit?: boolean;
}) {
  function actions(raw = '') {
    const names = raw
      .split(',')
      .map((name) => name.trim())
      .filter(Boolean);
    if (names.some((name) => name !== '*' && !BROWSER_ACTIONS.includes(name))) {
      throw new Error('invalid Browser Use action policy; refusing dispatch');
    }
    return new Set(names);
  }
  async function approve(
    command: BrowserCommand,
    target: () => { url: string; identity: string },
    signal?: AbortSignal,
    /** Upload only: resolves the target (a `target` spec becomes a `ref` on the
     *  command) and the frame document that would receive the files. Called
     *  before asking and again before returning, so the approval is bound to
     *  the real receiving frame, not just the top page. */
    uploadReceiver?: () => Promise<UploadReceiverBinding>,
    /** The command's clock: it stands still while the person is asked, so
     *  the time they take is not the page's slowness. */
    userWait?: UserWait,
    /** Whether the page the step acts on shows payment evidence
     *  (payment-evidence.ts); read for submit candidates and payment buttons. */
    paymentEvidence?: () => Promise<boolean>,
    options?: { forceConfirm?: boolean; forceSubmit?: boolean; refName?: (ref: string) => string | undefined }
  ): Promise<{ receiver?: string }> {
    const denied = actions(host.denyActions);
    const confirmation = actions(host.confirmActions);
    const names = [command.action, ...(command.steps || []).map((step) => step.action || '')];
    if (denied.has('*') || names.some((name) => denied.has(name))) {
      throw new Error('Browser Use action is denied by policy; nothing was dispatched');
    }
    const stepInfo = classifyCommandSteps(command, options?.refName);
    const defaultGateEnabled = host.confirmSubmit !== false;
    const confirmed =
      options?.forceConfirm === true || confirmation.has('*') || names.some((name) => confirmation.has(name));
    const isUpload = command.action === 'upload';
    const uploads = defaultGateEnabled && isUpload;
    const forcedSubmit = defaultGateEnabled && options?.forceSubmit === true && stepInfo.hasSubmitCandidate;
    const mayNeedPaymentProbe = defaultGateEnabled && (stepInfo.hasPaymentButton || stepInfo.hasSubmitCandidate);
    if (!mayNeedPaymentProbe && !uploads && !confirmed) return {};
    const pageHasPayment =
      defaultGateEnabled && stepInfo.hasSubmitCandidate && !stepInfo.hasPaymentButton && paymentEvidence
        ? await paymentEvidence()
        : false;
    const payment =
      defaultGateEnabled && (stepInfo.hasPaymentButton || (stepInfo.hasSubmitCandidate && pageHasPayment));
    const kinds: BrowserApprovalKind[] = [];
    if (payment || forcedSubmit) {
      for (const kind of stepInfo.paymentKinds) {
        if (kind === 'post' && stepInfo.hasPaymentButton) kinds.push('post');
        else if (kind === 'submit' && (stepInfo.hasPaymentButton || pageHasPayment || forcedSubmit)) {
          kinds.push('submit');
        }
      }
    }
    if (uploads) kinds.push('upload');
    if (confirmed) kinds.push('confirm');
    if (!kinds.length) return {};
    const files = isUpload ? await snapshotUploadFiles(command) : [];
    const receiver = isUpload ? await uploadReceiver?.() : undefined;
    const original = target();
    const serialized = JSON.stringify(command);
    if (signal?.aborted) throw signal.reason || new Error('approval cancelled');
    const releaseWait = userWait?.begin();
    let allowed: boolean;
    try {
      allowed = await host.ask(
        {
          action: command.action,
          url: original.url,
          sessionId: command.session_id || '',
          target: describeApprovalTargets(command, original.identity),
          paths: command.paths || [],
          kinds,
          ...(command.session_life ? { sessionLife: command.session_life } : {}),
          ...(payment ? { payment: true } : {}),
          ...(command.unattended_run === true
            ? { unattended: true, unattendedAgent: String(command.unattended_agent || '').trim() }
            : {}),
          ...(files.length
            ? {
                files: files.map(({ path, size }) => ({ path, size })),
                receiverOrigin: originOfUrl(receiver?.url || ''),
              }
            : {}),
        },
        signal
      );
    } finally {
      releaseWait?.();
    }
    if (signal?.aborted) throw signal.reason || new Error('approval cancelled');
    const current = target();
    if (!allowed) throw new Error(browserNotApproved());
    if (
      current.identity !== original.identity ||
      current.url !== original.url ||
      JSON.stringify(command) !== serialized
    ) {
      throw new Error(TARGET_CHANGED);
    }
    await assertUploadFilesUnchanged(files);
    if (signal?.aborted || target().identity !== original.identity || target().url !== original.url)
      throw new Error('approval target changed before dispatch');
    if (receiver && (await uploadReceiver?.())?.key !== receiver.key) {
      throw new Error(TARGET_CHANGED);
    }
    return { receiver: receiver?.key };
  }
  return { approve };
}
