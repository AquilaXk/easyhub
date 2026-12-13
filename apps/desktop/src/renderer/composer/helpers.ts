import type React from 'react';
import {
  type Dispatch,
  type MutableRefObject,
  type SetStateAction,
  useCallback,
  useContext,
  useEffect,
  useRef,
} from 'react';
// biome-ignore format: @ts-expect-error must precede the specifier
// @ts-expect-error The shared TUI module is plain ESM and has no declaration file.
import { shouldFoldPastedText } from '../../../../../src/tui/paste-text-policy.mjs';
import { restoreDraftHandoff } from '../composer-attachment-restore';
import {
  composerAttachmentsCarryOver,
  composerDraftAfterScopeChange,
  composerScopeOpensFreshDraft,
  dropComposerDraft,
  persistComposerDrafts,
  stashComposerAttachments,
  stashComposerDraft,
  stashedComposerDraft,
  takeDraftPromotion,
  takeStashedComposerAttachments,
} from '../composer-draft';
import { type ComposerAttachment, pastedTextFields } from '../composer-support';
import { SteerContext } from '../steer-actions';
import type { useComposerAttachments } from '../use-composer-attachments';
import type { ComposerImeNewline } from '../use-composer-ime';
import type { SubmittedDraft } from '../use-composer-submission';

export type ComposerAttachmentsApi = ReturnType<typeof useComposerAttachments>;

// Perf diagnostics (EASYHUB_DESKTOP_PERF=1): keystroke→paint latency, logged
// only when a frame is actually slow.
export function sampleKeystrokePaint(pending: MutableRefObject<boolean>) {
  if (!window.easyhubDesktop?.perfLog || pending.current) return;
  pending.current = true;
  const inputAt = performance.now();
  window.requestAnimationFrame(() =>
    window.requestAnimationFrame(() => {
      pending.current = false;
      const ms = performance.now() - inputAt;
      if (ms >= 25) window.easyhubDesktop?.perfLog?.(`composer-keystroke paint=${ms.toFixed(0)}ms`);
    })
  );
}

function pastedFiles(clipboard: DataTransfer): File[] {
  const itemFiles = Array.from(clipboard.items || [])
    .filter((item) => item.kind === 'file')
    .map((item) => item.getAsFile())
    .filter((file): file is File => Boolean(file));
  return itemFiles.length ? itemFiles : Array.from(clipboard.files);
}

/** Rich copies (Word, Excel, browsers) carry a rendered image beside their text, so files attach only when the clipboard holds no plain text. */
export function handleComposerPaste(
  event: React.ClipboardEvent<HTMLTextAreaElement>,
  {
    attachFiles,
    attachmentSequence,
    insertAttachment,
  }: {
    attachFiles: ComposerAttachmentsApi['attachFiles'];
    attachmentSequence: ComposerAttachmentsApi['attachmentSequence'];
    insertAttachment: ComposerAttachmentsApi['insertAttachment'];
  }
) {
  const text = event.clipboardData.getData('text/plain').replace(/\r\n?/g, '\n');
  const files = text.trim() ? [] : pastedFiles(event.clipboardData);
  if (files.length) {
    event.preventDefault();
    void attachFiles(files);
    return;
  }
  if (!shouldFoldPastedText(text)) return;
  const id = attachmentSequence.current++;
  const inserted = insertAttachment({
    id,
    ...pastedTextFields(id, text),
    kind: 'text',
    mimeType: 'text/plain',
    source: 'paste',
    chipOnly: true,
  });
  if (inserted) event.preventDefault();
}

/** Identity-scope transition: park the text of the pane being left, then open
 *  the incoming one with what it parked, or, when the draft left became this
 *  session, with the text it holds. Every transient surface (palettes,
 *  selector, notice, drag) resets with it. Returns whether the draft left
 *  became the incoming session. */
export function switchComposerIdentity({
  identityScope,
  previousScope,
  textarea,
  draftRef,
  composingRef,
  suppressImeLineBreakRef,
  imeNewlineRef,
  historyNavigation,
  attachmentsRef,
  resetAttachments,
  replaceAttachments,
  palettes,
  selector,
  setDraft,
  clearNotice,
  setComposerFocused,
  setDraggingFiles,
}: {
  identityScope: string;
  previousScope: string;
  textarea: { current: HTMLTextAreaElement | null };
  draftRef: { current: string };
  composingRef: { current: boolean };
  suppressImeLineBreakRef: { current: boolean };
  imeNewlineRef: { current: ComposerImeNewline };
  historyNavigation: { current: { index: number; seed: string } };
  attachmentsRef: { current: ComposerAttachment[] };
  resetAttachments(): void;
  replaceAttachments(attachments: ComposerAttachment[]): void;
  palettes: { reset(): void; invalidateSearch(): void };
  selector: { reset(): void };
  setDraft: Dispatch<SetStateAction<string>>;
  clearNotice(): void;
  setComposerFocused(focused: boolean): void;
  setDraggingFiles(dragging: boolean): void;
}): boolean {
  // Park the text the user typed in the tab being left, so returning to
  // that tab hands it back instead of opening empty. A draft that became
  // this session is never shown again: nothing is parked under it.
  const promotingDraft = takeDraftPromotion(previousScope, identityScope);
  const leavingElement = textarea.current;
  if (promotingDraft) {
    dropComposerDraft(previousScope);
  } else {
    stashComposerDraft(
      previousScope,
      document.activeElement === leavingElement && leavingElement ? leavingElement.value : draftRef.current
    );
  }
  const typingElement = textarea.current;
  const typingLive = document.activeElement === typingElement;
  // A fresh New Task pane is the exception: it ALWAYS opens clean.
  const freshDraft = composerScopeOpensFreshDraft(identityScope);
  const parkedAttachments = takeStashedComposerAttachments(identityScope);
  if (composerAttachmentsCarryOver({ freshDraft, promotingDraft, parkedCount: parkedAttachments.length })) {
    stashComposerAttachments(previousScope, []);
  } else {
    stashComposerAttachments(previousScope, attachmentsRef.current);
    resetAttachments();
    replaceAttachments(parkedAttachments);
  }
  composingRef.current = false;
  suppressImeLineBreakRef.current = false;
  imeNewlineRef.current = { pending: null, done: false };
  palettes.invalidateSearch();
  setDraft((current) => {
    const next = composerDraftAfterScopeChange({
      currentDraft: current,
      liveDomDraft: typingElement?.value ?? current,
      typingLive,
      stashedDraft: stashedComposerDraft(identityScope),
      sameConversation: promotingDraft,
    });
    draftRef.current = next;
    return next;
  });
  clearNotice();
  setComposerFocused(false);
  palettes.reset();
  setDraggingFiles(false);
  selector.reset();
  historyNavigation.current = { index: -1, seed: '' };
  return promotingDraft;
}

// The document listener can survive many composer renders. Keep its
// lexical environment separate from submit and the rest of the pane.
export function usePersistDraftOnHide(
  identityScope: string,
  textarea: React.RefObject<HTMLTextAreaElement | null>,
  draftRef: React.RefObject<string>
) {
  useEffect(() => {
    const save = (event: Event): void => {
      if (event.type === 'visibilitychange' && document.visibilityState !== 'hidden') return;
      const element = textarea.current;
      stashComposerDraft(
        identityScope,
        document.activeElement === element && element ? element.value : draftRef.current
      );
      persistComposerDrafts();
    };
    document.addEventListener('visibilitychange', save);
    window.addEventListener('pagehide', save);
    return () => {
      document.removeEventListener('visibilitychange', save);
      window.removeEventListener('pagehide', save);
    };
  }, [identityScope, textarea, draftRef]);
}

/** A message taken back from the transcript (✕ on an unread bubble, an
 *  answer that did not go out) returns to this editor. While `held`, the
 *  transcript is the outgoing session's and this editor is not its own: none is lent. */
export function useComposerSteerHandoff({
  held,
  activeIdentityScope,
  recoveryScopeRef,
  draftRef,
  attachmentsRef,
  replaceAttachments,
  restoredAttachments,
  mergeRestoredAttachments,
  setDraft,
  historyNavigation,
  textarea,
  showNotice,
  keepSubmissionId,
}: {
  held: boolean;
  activeIdentityScope: { current: string };
  recoveryScopeRef: { current: string };
  draftRef: { current: string };
  attachmentsRef: ComposerAttachmentsApi['attachmentsRef'];
  replaceAttachments: ComposerAttachmentsApi['replaceAttachments'];
  restoredAttachments: ComposerAttachmentsApi['restoredAttachments'];
  mergeRestoredAttachments: ComposerAttachmentsApi['mergeRestoredAttachments'];
  setDraft: Dispatch<SetStateAction<string>>;
  historyNavigation: { current: { index: number; seed: string } };
  textarea: { current: HTMLTextAreaElement | null };
  showNotice: (notice: string) => void;
  keepSubmissionId: (submissionId: string) => void;
}) {
  const steer = useContext(SteerContext);
  useEffect(() => {
    if (!steer || held) return undefined;
    const handoff: typeof steer.draft.current = {
      scope: () => activeIdentityScope.current,
      recoveryScope: () => recoveryScopeRef.current,
      restore(value, { ifEmpty = false, replace = false, notice, submissionId } = {}) {
        const holdsNothing = !draftRef.current.trim() && attachmentsRef.current.length === 0;
        if (
          !restoreDraftHandoff(
            { draftRef, attachmentsRef, replaceAttachments, restoredAttachments, mergeRestoredAttachments, setDraft },
            value,
            { ifEmpty, replace }
          )
        )
          return false;
        // Only a draft that is that message alone resends it; one joined to typed text is a new message.
        if (submissionId && (holdsNothing || replace)) keepSubmissionId(submissionId);
        historyNavigation.current = { index: -1, seed: '' };
        if (notice) showNotice(notice);
        window.setTimeout(() => textarea.current?.focus(), 0);
        return true;
      },
    };
    steer.draft.current = handoff;
    return () => {
      if (steer.draft.current === handoff) steer.draft.current = null;
    };
  }, [
    steer,
    held,
    activeIdentityScope,
    recoveryScopeRef,
    draftRef,
    attachmentsRef,
    replaceAttachments,
    restoredAttachments,
    mergeRestoredAttachments,
    setDraft,
    showNotice,
    historyNavigation,
    textarea,
    keepSubmissionId,
  ]);
}

/** Coordinates sends and goal starts that happen while a newly focused session's
 *  lane is still loading (`held`), dropping them if the user leaves, edits, or
 *  the lane fails to load. */
export function useHeldSessionLanding<SendSource>({
  held,
  laneUnavailable,
  identityScope,
  activeIdentityScope,
  draft,
  draftRef,
  attachments,
  attachmentsRef,
  sendBlockedRef,
  sendNow,
  goalDisabled,
  executeSlash,
}: {
  held: boolean;
  laneUnavailable: boolean;
  identityScope: string;
  activeIdentityScope: { current: string };
  draft: string;
  draftRef: { current: string };
  attachments: ComposerAttachment[];
  attachmentsRef: { current: ComposerAttachment[] };
  sendBlockedRef: { current: boolean };
  sendNow: (slash?: string, source?: SendSource, submitted?: SubmittedDraft) => Promise<void>;
  goalDisabled: boolean;
  executeSlash: (command: string) => Promise<boolean>;
}) {
  const heldRef = useRef(held);
  heldRef.current = held;
  const laneUnavailableRef = useRef(laneUnavailable);
  laneUnavailableRef.current = laneUnavailable;
  const landings = useRef<Array<{ scope: string; settle(landed: boolean): void }>>([]);
  const afterLanding = useCallback((): Promise<boolean> => {
    if (!heldRef.current) return Promise.resolve(true);
    if (laneUnavailableRef.current) return Promise.resolve(false);
    return new Promise((settle) => landings.current.push({ scope: activeIdentityScope.current, settle }));
  }, [activeIdentityScope]);
  // biome-ignore lint/correctness/useExhaustiveDependencies: identityScope settles what waits for a session the composer left; the body reads it through the ref
  useEffect(() => {
    const scope = activeIdentityScope.current;
    const waiting = held && !laneUnavailable;
    const settled = landings.current.filter((entry) => !waiting || entry.scope !== scope);
    if (!settled.length) return;
    landings.current = landings.current.filter((entry) => !settled.includes(entry));
    for (const entry of settled) entry.settle(!held && entry.scope === scope);
  }, [held, laneUnavailable, identityScope]);

  const sendNowRef = useRef(sendNow);
  sendNowRef.current = sendNow;
  // The send waiting for the landing is for the draft as it was: an edit or clear drops it.
  const waitingSend = useRef<{ draft: string; attachments: ComposerAttachment[] } | null>(null);
  const send = useCallback(
    async (slash = '', source: SendSource = 'form-submit' as SendSource, submitted?: SubmittedDraft) => {
      if (sendBlockedRef.current) {
        submitted?.settle(false);
        return;
      }
      if (!heldRef.current) return sendNow(slash, source, submitted);
      // Words not in the editor yet wait there, where an edit drops the send.
      submitted?.settle(false);
      const waiting = { draft: submitted?.draft ?? draftRef.current, attachments: attachmentsRef.current };
      waitingSend.current = waiting;
      if (!(await afterLanding()) || waitingSend.current !== waiting) return;
      waitingSend.current = null;
      // The link dropped while the lane landed: the words stay in the editor.
      if (sendBlockedRef.current) return;
      return sendNowRef.current(slash, source);
    },
    [sendNow, afterLanding, attachmentsRef, draftRef, sendBlockedRef]
  );
  useEffect(() => {
    const waiting = waitingSend.current;
    if (waiting && (waiting.draft !== draft || waiting.attachments !== attachments)) waitingSend.current = null;
  }, [draft, attachments]);

  const goalDisabledRef = useRef(goalDisabled);
  goalDisabledRef.current = goalDisabled;
  const executeSlashRef = useRef(executeSlash);
  executeSlashRef.current = executeSlash;
  // A goal started before the lane lands starts once it has, if the session's own state still takes one. One goal at
  // most waits: a later start replaces it, and the replaced start answers with the outcome of the one that replaced it.
  const waitingGoal = useRef<{ replacedBy?: Promise<boolean> } | null>(null);
  const startGoal = useCallback(
    (command: string): Promise<boolean> => {
      const slot: { replacedBy?: Promise<boolean> } = {};
      const start = afterLanding().then((landed) => {
        if (slot.replacedBy) return slot.replacedBy;
        if (waitingGoal.current === slot) waitingGoal.current = null;
        return landed && !goalDisabledRef.current && executeSlashRef.current(command);
      });
      if (waitingGoal.current) waitingGoal.current.replacedBy = start;
      waitingGoal.current = slot;
      return start;
    },
    [afterLanding]
  );

  return { send, startGoal };
}
