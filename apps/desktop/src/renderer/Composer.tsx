import type React from 'react';
import { type FormEvent, memo, type ReactNode, useCallback, useEffect, useLayoutEffect, useRef, useState } from 'react';
import type {
  DesktopAbortOptions,
  DesktopModelSelection,
  DesktopPromptContent,
  DesktopSubmitOptions,
  SessionSnapshot,
} from '../shared/contract';
import { useAgentRoute } from './acp-agent-status';
import { backfillAgentChatRoute } from './agent-chat-route';
import { BtwCard, useBtwCard } from './BtwCard';
import { ComposerBanners } from './ComposerBanners';
import {
  ComposerFooter,
  type ComposerModelControlProps,
  ComposerModelControls,
  ComposerModelLine,
} from './ComposerFooter';
import { ComposerPastedTextDialog } from './ComposerPastedTextDialog';
import {
  handleComposerPaste,
  sampleKeystrokePaint,
  switchComposerIdentity,
  useComposerSteerHandoff,
  useHeldSessionLanding,
  usePersistDraftOnHide,
} from './composer/helpers';
import { ComposerInputRow, ComposerPalettes } from './composer/palettes-and-input';
import { attachmentContextNotice } from './composer-attachments';
import { useOneLineOverflow } from './composer-card-layout';
import {
  dropComposerDraft,
  noteComposerContent,
  stashComposerAttachments,
  stashComposerDraft,
  stashComposerTags,
  stashedComposerDraft,
  takeStashedComposerAttachments,
} from './composer-draft';
import { draftAskingMore, roomAskCandidates, roomAskTargets, useComposerRoomMembers } from './composer-room-ask';
import { shouldRemoveSelectedSkill, useComposerSkill } from './composer-skill';
import { disabledMentionedSkills, useComposerSkillHighlight, useSkillCatalog } from './composer-skill-mentions';
import { createSlashExecutor } from './composer-slash-executor';
import { ATTACHMENT_ACCEPT, COMPOSER_PLACEHOLDERS } from './composer-support';
import { AttachmentChips, composerPlaceholder, DictationOverlay } from './composer-surfaces';
import { ComposerWaitingCommandCard, type WaitingCommandState } from './composer-waiting-command';
import type { PendingPromptItem } from './conversation-prompt-items';
import { useConversationReleaseHold } from './conversation-release';
import { t } from './i18n';
import { useMobileRemoteSurface } from './mobile-surface';
import { readCachedModelCatalog } from './model-catalog-cache';
import { modelOffersUltrafast } from './model-route-utils';
import { useNativeImagePaste } from './native-image-paste';
import { useNextMessageSuggestion } from './next-message-suggestion';
import { useRemoteSendBlocked } from './RemoteConnectionBanner';
import { ReplyQuoteBlocks } from './ReplyQuoteBlocks';
import { hasSendablePromptContent, shouldStopComposerGeneration } from './renderer-logic.mjs';
import { onSideChatRequest, useReplyQuotes } from './reply-quotes';
import { effortAutoField } from './route-auto-effort';
import type { RouteSessionChoice } from './route-editor-panes';
import type { CommandSurface as CommandSurfaceName, SettingsSection } from './slash-commands';
import { useSurfaceActive } from './surface-activity';
import { touchPrimaryPointer } from './surface-input-focus';
import { useComposerAttachments } from './use-composer-attachments';
import { useComposerCapability } from './use-composer-capability';
import { useComposerDictation, withTranscript } from './use-composer-dictation';
import { useComposerExternalDraft } from './use-composer-external-draft';
import { useComposerFocus } from './use-composer-focus';
import { useComposerHistory } from './use-composer-history';
import { isImeComposingEvent, useComposerIme } from './use-composer-ime';
import { useComposerKeyboard } from './use-composer-keyboard';
import { useComposerMessageSelector } from './use-composer-message-selector';
import { useComposerNotice } from './use-composer-notice';
import { useComposerPalettes } from './use-composer-palettes';
import { useComposerPromptRestore } from './use-composer-prompt-restore';
import { useComposerRoomTags } from './use-composer-room-tags';
import { type SubmittedDraft, useComposerSubmission } from './use-composer-submission';
import { VisualizeFeedbackCards } from './VisualizeFeedbackCards';
import { useVisualizeFeedback, visualizeFeedbackPending } from './visualize-feedback-store';

export type ComposerProps = {
  /** Opens a staged attachment in the editor pane (the transcript's file opener). */
  onOpenFile?: (project: string, rel: string, line?: number, accessToken?: string) => void;
  turnBusy: boolean;
  commandBusy: boolean;
  transitioning: boolean;
  /** The session this composer belongs to is not loaded yet (the pane was just pointed at it): a send or a goal started
   *  now waits for its lane, and runs with that session's own state once the lane lands. */
  held?: boolean;
  /** The held session's lane cannot be read: what waits for it is dropped, and the draft stays as it is. */
  laneUnavailable?: boolean;
  focusRequest: number;
  historyScope: string;
  /** Which conversation this composer paints — the session id, or
   *  `draft:<draftId>` for a New Task pane. State resets key on THIS, not on
   *  historyScope: staging a project on the SAME draft keeps the in-flight
   *  text, while pressing New task mints a new identity that opens clean. */
  identityScope: string;
  recoveryScope: string;
  projectScope: string;
  /** This pane's session, so route changes address it instead of whatever the
   *  window happens to be focused on. */
  sessionId?: string;
  hasConversation: boolean;
  promptHistoryList?: unknown[];
  provider: string;
  model: string;
  effort: string;
  turnEffort?: string;
  fast: boolean;
  fastCapable: boolean;
  /** Explicit per-route Auto reasoning choice (`true` = Auto, `false` = manual level). */
  effortAuto?: boolean;
  modelParameters?: Record<string, string>;
  contextPercent?: number;
  contextTokens?: number;
  draftMode?: boolean;
  onDraftModelSelection?: (selection: DesktopModelSelection) => void;
  onRoutePreferenceApplied?: (selection: DesktopModelSelection, options?: { modelChoice?: boolean }) => void;
  /** A conversation's workflow / delegation rows in the model menu. */
  sessionChoices?: RouteSessionChoice[];
  /** Session readout seated right after the model trigger — the context
   *  gauge. */
  modelAside?: ReactNode;
  /** The line under the card's left end: the last turn's speed and cache hit. */
  usageReadout?: ReactNode;
  /** Before the first message: the Project / Workflow / Delegation / Branch
   *  pickers. On a desktop they take the line under the card; a phone shows
   *  them in a line of their own above it. */
  contextBar?: ReactNode;
  /** Messages sent while the turn runs that the model has not read yet. */
  steerItems?: PendingPromptItem[];
  pendingSubmissionIds?: Array<string | number>;
  onQueuedRestored?: (ids: string[]) => void;
  /** A slash command sent mid-turn that the session holds for the turn's end. */
  onSlashHeld?: (text: string) => void;
  /** A prompt another device cancelled, handed back to the device that sent it. */
  promptRestore?: { id: string; ids: string[]; text: string; device: string; at: number } | null;
  /** Rewindable user prompts (oldest → newest) for the Esc-Esc selector. */
  userMessages?: Array<{ id: string; text: string }>;
  submit: (content: DesktopPromptContent, options?: DesktopSubmitOptions) => Promise<unknown>;
  abort: (options?: DesktopAbortOptions) => Promise<unknown>;
  invokeResult: <T>(action: () => T | Promise<T>) => Promise<T | undefined>;
  applySnapshot: (snapshot: SessionSnapshot | null) => void;
  onNewTask: () => void;
  /** Session-pane /clear · /new: close this session's tab and open a New
   *  Task in its place with the session's settings inherited. */
  onClearToNewTask?: () => void;
  onResumeSession: (id: string) => void;
  onOpenSessions: () => void;
  onOpenProjects: () => void;
  onOpenSettings: (section?: SettingsSection | null) => void;
  onOpenCommandSurface: (surface: CommandSurfaceName) => void;
  /** /inherit carries this session into a new one in place. */
  onInherit?: () => Promise<boolean>;
  dropTargetRef: React.RefObject<HTMLElement | null>;
  /** This pane is the focused, visible one. A payload shared into the app from
   *  outside (share sheet) may only land in a composer the user can see. */
  paneActive?: boolean;
  /** Replaces the rotating placeholder (a pending question: sending answers it). */
  placeholderOverride?: string;
  /** The session panel is a column beside the pane and carries the model,
   *  route, usage and context: the composer is input, attachments and send. */
  bare?: boolean;
  /** Agent mode: a one-line messenger bar with the agent's route shown
   *  read-only under it; `/` and `$` are plain text, and `@` tags the room
   *  member who answers. */
  agentMode?: boolean;
  /** Optional pre-send title for a New task draft before its first message. */
  draftTitle?: string;
  onDraftTitleChange?: (title: string) => void;
  onDraftTitleSubmit?: (title: string) => void;
  /** Active shell command waiting for interactive stdin input. */
  waitingCommand?: WaitingCommandState | null;
  onSendWaitingCommandInput?: (id: string, line: string) => unknown;
};

export const Composer = memo(function Composer(props: ComposerProps) {
  const {
    onOpenFile,
    turnBusy,
    commandBusy,
    transitioning,
    held = false,
    laneUnavailable = false,
    focusRequest,
    historyScope,
    identityScope,
    recoveryScope,
    projectScope,
    sessionId,
    hasConversation,
    promptHistoryList,
    provider,
    model,
    effort,
    turnEffort,
    fast,
    fastCapable,
    effortAuto,
    modelParameters,
    contextPercent,
    contextTokens,
    draftMode,
    onDraftModelSelection,
    onRoutePreferenceApplied,
    sessionChoices,
    modelAside,
    usageReadout,
    contextBar,
    steerItems,
    pendingSubmissionIds,
    onQueuedRestored,
    onSlashHeld,
    promptRestore,
    userMessages,
    submit,
    abort,
    invokeResult,
    applySnapshot,
    onOpenSettings,
    dropTargetRef,
    paneActive = true,
    placeholderOverride,
    agentMode = false,
    bare = false,
    draftTitle,
    onDraftTitleChange,
    onDraftTitleSubmit,
    waitingCommand = null,
    onSendWaitingCommandInput,
  } = props;
  // A page reloaded or relaunched while a prompt was half-typed opens with it.
  const [draft, setDraft] = useState(() => stashedComposerDraft(identityScope));
  const [localDraftTitle, setLocalDraftTitle] = useState('');
  const [dismissedWaitingId, setDismissedWaitingId] = useState('');
  const [queuedAfterTask, setQueuedAfterTask] = useState<string | null>(null);
  const effectiveDraftTitle = draftTitle ?? localDraftTitle;
  const setEffectiveDraftTitle = useCallback(
    (next: string) => {
      if (onDraftTitleChange) onDraftTitleChange(next);
      else setLocalDraftTitle(next);
    },
    [onDraftTitleChange]
  );
  const [submitting, setSubmitting] = useState(false);
  const [submissionRecoveryVersion, setSubmissionRecoveryVersion] = useState(0);
  const submittingRef = useRef(false);
  const mountedRef = useRef(true);
  // A failed transport acknowledgement may still have landed in the session.
  // Reuse the same id when the exact restored payload is retried so daemon-side
  // idempotency acknowledges it instead of posting a duplicate user message.
  const submissionRetryRef = useRef<{ key: string; id: string } | null>(null);
  const { showNotice: showComposerNotice, clearNotice } = useComposerNotice();
  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);
  const [composerFocused, setComposerFocused] = useState(false);
  const activeIdentityScope = useRef(identityScope);
  const recoveryScopeRef = useRef(recoveryScope);
  recoveryScopeRef.current = recoveryScope;
  const skillSelection = useComposerSkill(identityScope);
  const textarea = useRef<HTMLTextAreaElement>(null);
  const paletteAnchor = useRef<HTMLFormElement>(null);
  const composingRef = useRef(false);
  const suppressImeLineBreakRef = useRef(false);
  const draftRef = useRef(draft);
  draftRef.current = draft;
  const escapeClearAtRef = useRef(0);
  const composerPaintSamplePending = useRef(false);
  const transitioningRef = useRef(transitioning);
  transitioningRef.current = transitioning;
  // Voice → send in one press: the take's words, joined to the draft, are sent in the commit that ends the take. The
  // editor shows them only when the send cannot go out (no model, a chip still loading, a lane not landed yet).
  const voiceSubmitRef = useRef<(text: string, take: Omit<SubmittedDraft, 'draft'>) => void>(() => {});
  const dictation = useComposerDictation({
    keysActive: paneActive,
    identityScope,
    sessionId,
    projectScope,
    transitioningRef,
    textarea,
    setDraft,
    invokeResult,
    showNotice: showComposerNotice,
    requestVoiceInstall: useCallback(() => onOpenSettings('voice'), [onOpenSettings]),
    onTranscriptSubmit: useCallback(
      (text: string, take: Omit<SubmittedDraft, 'draft'>) => voiceSubmitRef.current(text, take),
      []
    ),
  });
  const history = useComposerHistory({ historyScope, promptHistoryList });
  // Recoveries parked for a conversation join its draft once the identity switch below has opened that draft:
  // drained first, the switch would park them with the conversation being left.
  const [recoveryDrainScope, setRecoveryDrainScope] = useState(recoveryScope);
  const {
    attachments,
    attachmentsRef,
    pendingLoads,
    attachmentError,
    setAttachmentError,
    attachmentInfo,
    setAttachmentInfo,
    draggingFiles,
    setDraggingFiles,
    attachmentSequence,
    fileInput,
    insertAttachment,
    clearAttachments,
    removeAttachments,
    removeAttachment,
    updatePastedText,
    replaceAttachments,
    attachFiles,
    restoredAttachments,
    mergeRestoredAttachments,
    resetAttachments,
  } = useComposerAttachments({
    draftRef,
    setDraft,
    textarea,
    historyNavigation: history.navigation,
    transitioningRef,
    projectScope,
    recoveryScope: recoveryDrainScope,
    submissionRecoveryVersion,
    dropTargetRef,
  });
  useConversationReleaseHold(
    () =>
      draftRef.current.length > 0 ||
      attachmentsRef.current.length > 0 ||
      history.navigation.current.index >= 0 ||
      submissionRetryRef.current !== null
  );
  // Attachment, slash-usage and submission failures surface as error toasts;
  // the state is consumed so the same failure can raise a toast again.
  // A file that went by its path instead is told as information, or inside
  // the error toast when a failure arrives with it.
  useEffect(() => {
    if (!attachmentError && !attachmentInfo) return;
    showComposerNotice(
      [attachmentError, attachmentInfo].filter(Boolean).join('\n'),
      attachmentError ? 'error' : 'info'
    );
    setAttachmentError('');
    setAttachmentInfo('');
  }, [attachmentError, attachmentInfo, setAttachmentError, setAttachmentInfo, showComposerNotice]);
  // Large PDF sets get one size notice before sending, again only when the
  // estimate changes.
  const attachmentNotice = attachmentContextNotice(attachments);
  const shownAttachmentNotice = useRef('');
  useEffect(() => {
    if (attachmentNotice === shownAttachmentNotice.current) return;
    shownAttachmentNotice.current = attachmentNotice;
    if (attachmentNotice) showComposerNotice(attachmentNotice, 'info');
  }, [attachmentNotice, showComposerNotice]);
  useComposerExternalDraft({
    draftRef,
    setDraft,
    textarea,
    historyNavigation: history.navigation,
    attachFiles,
    shareActive: paneActive && !transitioning,
  });
  const { invokeCapabilityResult, invokeCapability } = useComposerCapability({
    invokeResult,
    applySnapshot,
    sessionId,
  });
  // The message selector's rewind holds the editor while it runs; a scope
  // switch releases it.
  const [restoring, setRestoring] = useState(false);
  // biome-ignore lint/correctness/useExhaustiveDependencies: historyScope is the reset trigger; the body does not read it
  useEffect(() => setRestoring(false), [historyScope]);
  // The prompt this pane sent last that has not settled: Esc interrupts it
  // before the busy snapshot paints.
  const pendingSubmissionId =
    !draftMode && Array.isArray(pendingSubmissionIds)
      ? String(pendingSubmissionIds[pendingSubmissionIds.length - 1] || '').trim()
      : '';
  useComposerPromptRestore({
    promptRestore,
    sessionId: sessionId || '',
    setDraft,
    draftRef,
    textarea,
    onQueuedRestored,
  });
  const selector = useComposerMessageSelector({
    sessionId: sessionId || '',
    userMessages,
    restoring,
    setRestoring,
    invokeCapability,
    setDraft,
    textarea,
    historyNavigation: history.navigation,
    showNotice: showComposerNotice,
  });
  const skillCatalog = useSkillCatalog(sessionId, projectScope);
  const isEnabledSkill = useCallback((name: string) => skillCatalog.enabled.has(name), [skillCatalog]);
  // A group room's members: /ask and the + menu address one of them.
  const roomMembers = useComposerRoomMembers(sessionId);
  const askTargets = roomAskTargets(draft, roomMembers);
  const askCandidates = composerFocused && paneActive && !agentMode ? roomAskCandidates(draft, roomMembers) : [];
  const askMember = (agentId: string) => {
    const next = draftAskingMore(draftRef.current, agentId);
    draftRef.current = next;
    setDraft(next);
    queueMicrotask(() => textarea.current?.focus());
  };
  const agentRoute = useAgentRoute(provider, model);
  const palettes = useComposerPalettes({
    draft,
    identityScope,
    projectScope,
    paneActive,
    transitioning,
    composerFocused,
    selectorOpen: selector.open,
    skills: skillCatalog.selectable,
    userMessages,
    room: Boolean(roomMembers),
    plain: agentMode,
    notApplicable: agentRoute?.notApplicable,
  });
  const { setCaretOffset, slash, mention, skillMention } = palettes;
  const tags = useComposerRoomTags({
    identityScope,
    agentMode,
    roomMembers,
    draft,
    draftRef,
    setDraft,
    textarea,
    setCaretOffset,
    mention,
    composerFocused,
    paneActive,
    submit,
  });
  const taggedRef = tags.taggedRef;
  // A composer that goes away inside the app run (pane closed or rebuilt)
  // parks what it holds exactly as a tab switch does, and a fresh one opens
  // with what its identity parked.
  useLayoutEffect(() => {
    const restored = takeStashedComposerAttachments(activeIdentityScope.current);
    if (restored.length) replaceAttachments(restored);
    return () => {
      const scope = activeIdentityScope.current;
      const element = textarea.current;
      stashComposerDraft(scope, document.activeElement === element && element ? element.value : draftRef.current);
      stashComposerAttachments(scope, attachmentsRef.current);
      stashComposerTags(scope, taggedRef.current);
    };
  }, [attachmentsRef, replaceAttachments, taggedRef]);
  const skillHighlight = useComposerSkillHighlight({
    textarea,
    text: draft,
    isSkill: isEnabledSkill,
    disabled: transitioning || agentMode,
  });
  const offSkills = disabledMentionedSkills(draft, skillCatalog);
  const imeNewlineRef = useComposerIme({
    textarea,
    composingRef,
    suppressImeLineBreakRef,
    draftRef,
    setDraft,
    setCaretOffset,
  });
  // biome-ignore lint/correctness/useExhaustiveDependencies: must switch only when identityScope changes; the other captures are read at that moment and a re-run on their identity would reset the composer
  useLayoutEffect(() => {
    if (activeIdentityScope.current === identityScope) return;
    const previousScope = activeIdentityScope.current;
    activeIdentityScope.current = identityScope;
    const promoted = switchComposerIdentity({
      identityScope,
      previousScope,
      textarea,
      draftRef,
      composingRef,
      suppressImeLineBreakRef,
      imeNewlineRef,
      historyNavigation: history.navigation,
      attachmentsRef,
      resetAttachments,
      replaceAttachments,
      palettes,
      selector,
      setDraft,
      clearNotice,
      setComposerFocused,
      setDraggingFiles,
    });
    dictation.moveTo(identityScope, promoted);
    setLocalDraftTitle('');
    setQueuedAfterTask(null);
    // Keep palette triggers active when the textarea retains DOM focus across a
    // New task -> active session transition (so `/` and `@` open right away).
    if (document.activeElement === textarea.current) {
      setComposerFocused(true);
      setCaretOffset(textarea.current?.selectionStart ?? 0);
    }
  }, [identityScope, resetAttachments, clearNotice, palettes.reset, palettes.invalidateSearch, selector.reset]);
  useLayoutEffect(() => setRecoveryDrainScope(recoveryScope), [recoveryScope]);
  // A relay surface whose link is down (the connection line above says so) keeps the draft but sends nothing.
  const sendBlocked = useRemoteSendBlocked();
  const sendBlockedRef = useRef(sendBlocked);
  sendBlockedRef.current = sendBlocked;
  const placeholder = sendBlocked
    ? t('You can send once connected')
    : placeholderOverride ||
      composerPlaceholder({
        hasConversation,
        fallback: COMPOSER_PLACEHOLDERS[0],
      });
  // biome-ignore lint/correctness/useExhaustiveDependencies: setDraggingFiles identity is not guaranteed stable here; the effect must run only when transitioning changes
  useEffect(() => {
    if (!transitioning) return;
    setDraggingFiles(false);
  }, [transitioning]);
  useComposerFocus({ textarea, transitioning, focusRequest, paneActive });
  // Lets a message taken back tell an empty composer from one in use.
  const holdsContent = Boolean(draft.trim()) || attachments.length > 0;
  useEffect(() => {
    noteComposerContent(identityScope, holdsContent);
    return () => noteComposerContent(identityScope, false);
  }, [identityScope, holdsContent]);
  // Text sent or cleared is parked nowhere. A scope change first commits with
  // the previous scope's text, so only an emptying within one scope counts.
  const draftEmpty = !draft.trim();
  const emptiedScope = useRef(identityScope);
  useEffect(() => {
    const sameScope = emptiedScope.current === identityScope;
    emptiedScope.current = identityScope;
    if (sameScope && draftEmpty) dropComposerDraft(identityScope);
  }, [identityScope, draftEmpty]);
  // Leaving the screen (home button, app switch) is the last moment the page
  // is sure to run: the OS may kill it or a deploy may reload it afterwards.
  usePersistDraftOnHide(identityScope, textarea, draftRef);
  const [goalDialogOpen, setGoalDialogOpen] = useState(false);
  const [addMenuRequest, setAddMenuRequest] = useState(0);
  // biome-ignore lint/correctness/useExhaustiveDependencies: identityScope and paneActive are reset triggers; the effect body does not read them
  useEffect(() => setGoalDialogOpen(false), [identityScope, paneActive]);
  const [editingPasteId, setEditingPasteId] = useState<number | null>(null);
  // biome-ignore lint/correctness/useExhaustiveDependencies: identityScope and paneActive are reset triggers; the effect body does not read them
  useEffect(() => setEditingPasteId(null), [identityScope, paneActive]);
  const editingPaste = attachments.find((attachment) => attachment.id === editingPasteId);
  const btw = useBtwCard(sessionId, paneActive, selector.open || slash.open || mention.open || skillMention.open);
  const askSide = btw.ask;
  useEffect(() => {
    if (!sessionId || !paneActive) return;
    return onSideChatRequest((request) => {
      if (request.sessionId === sessionId) askSide(sessionId, request.question, request.quote);
    });
  }, [sessionId, paneActive, askSide]);
  const suggestion = useNextMessageSuggestion({
    sessionId: draftMode || agentMode ? undefined : sessionId,
    turnBusy,
    typing: draft !== '' && btw.card === null,
    idle:
      draft === '' &&
      attachments.length === 0 &&
      btw.card === null &&
      dictation.dictationState === 'idle' &&
      !sendBlocked &&
      !transitioning,
  });
  const acceptSuggestion = () => {
    const text = suggestion.take();
    if (!text) return false;
    draftRef.current = text;
    setDraft(text);
    return true;
  };
  const executeSlash = createSlashExecutor({
    draftMode,
    sessionId,
    onBtw: btw.ask,
    turnBusy,
    provider,
    model,
    agentRoute,
    effort,
    fast,
    fastCapable,
    effortAuto,
    modelParameters,
    ultrafastCapable: () =>
      modelOffersUltrafast(
        readCachedModelCatalog().models.find((entry) => entry.provider === provider && entry.model === model)
      ),
    onDraftModelSelection,
    onRoutePreferenceApplied,
    invokeResult,
    invokeCapabilityResult,
    applySnapshot,
    submit,
    setAttachmentError,
    clearNotice,
    showNotice: showComposerNotice,
    openGoalDialog: () => setGoalDialogOpen(true),
    openSkillMenu: () => setAddMenuRequest((request) => request + 1),
    onNewTask: props.onNewTask,
    // A bot room's thread is persistent: /clear empties it in place instead of
    // swapping the tab for a New Task.
    onClearToNewTask: agentMode ? undefined : props.onClearToNewTask,
    onResumeSession: props.onResumeSession,
    onOpenSessions: props.onOpenSessions,
    onOpenProjects: props.onOpenProjects,
    onOpenSettings,
    onOpenCommandSurface: props.onOpenCommandSurface,
    onInherit: props.onInherit,
    onSlashHeld,
  });

  // A bot chat that already runs on a model gives its still-empty bot route
  // that model (never overwriting a configured route).
  useEffect(() => {
    if (!agentMode || !sessionId || !provider || !model) return;
    void backfillAgentChatRoute(sessionId, {
      provider,
      model,
      ...(effort ? { effort } : {}),
      ...effortAutoField(effortAuto, true),
    }).catch(() => {});
  }, [agentMode, sessionId, provider, model, effort, effortAuto]);

  const resolveFallbackModel = useCallback(() => {
    if (!draftMode || (provider && model)) return;
    const first = readCachedModelCatalog().models.find((entry) => !entry.savedHidden && entry.provider && entry.model);
    if (!first) return;
    onDraftModelSelection?.({
      provider: first.provider,
      model: first.model,
      ...(first.defaultEffort ? { effort: first.defaultEffort } : {}),
    });
  }, [draftMode, model, onDraftModelSelection, provider]);

  const handleDraftTitleSubmitted = useCallback(
    (title: string) => {
      onDraftTitleSubmit?.(title);
      window.dispatchEvent(new window.CustomEvent('easyhub:draft-title-submit', { detail: { identityScope, title } }));
      setEffectiveDraftTitle('');
    },
    [identityScope, onDraftTitleSubmit, setEffectiveDraftTitle]
  );

  const {
    send: sendNow,
    stop,
    keepSubmissionId,
  } = useComposerSubmission({
    turnBusy,
    commandBusy,
    draftMode,
    queued: steerItems,
    recoveryScope,
    identityScope,
    textarea,
    draftRef,
    attachmentsRef,
    pendingLoads,
    transitioningRef,
    composingRef,
    submittingRef,
    submissionRetryRef,
    mountedRef,
    historyNavigation: history.navigation,
    setDraft,
    setSubmitting,
    setSubmissionRecoveryVersion,
    clearNotice,
    showNotice: showComposerNotice,
    setAttachmentError,
    removeAttachments,
    mergeRestoredAttachments,
    restoredAttachments,
    executeSlash,
    rememberPrompt: history.rememberPrompt,
    submit: tags.submitTagged,
    abort,
    onQueuedRestored,
    selectedSkill: skillSelection.name,
    onSkillSubmitted: skillSelection.submitted,
    sessionId,
    plainText: agentMode,
    modelMissing: !(provider && model),
    resolveFallbackModel,
    draftTitle: effectiveDraftTitle,
    onDraftTitleSubmitted: handleDraftTitleSubmitted,
  });
  useComposerSteerHandoff({
    held,
    activeIdentityScope,
    recoveryScopeRef,
    draftRef,
    attachmentsRef,
    replaceAttachments,
    restoredAttachments,
    mergeRestoredAttachments,
    setDraft,
    historyNavigation: history.navigation,
    textarea,
    showNotice: showComposerNotice,
    keepSubmissionId,
  });
  const goalDisabled = turnBusy || commandBusy || submitting || sendBlocked;
  const { send, startGoal } = useHeldSessionLanding({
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
  });
  // Pins and picks queued from the session's visualize panel make a message
  // sendable on their own.
  // Passages quoted from a reply do the same.
  const quotesPending = useReplyQuotes(sessionId).length > 0;
  const feedbackPending = visualizeFeedbackPending(useVisualizeFeedback(sessionId)) || quotesPending;
  const onSubmit = (event: FormEvent) => {
    event.preventDefault();
    void send('', 'form-submit');
  };
  const { selectMention, selectSkillMention, onKeyDown } = useComposerKeyboard({
    draft: {
      value: draft,
      set: setDraft,
      ref: draftRef,
      textarea,
      setCaretOffset,
    },
    slash,
    mention,
    skillMention,
    selector,
    history: {
      entries: history.entries,
      navigation: history.navigation,
      seedAttachments: history.seedAttachments,
      attachmentsRef,
      replaceAttachments,
    },
    runtime: {
      turnBusy,
      draftMode,
      pendingSubmissionId,
      attachments,
      escapeClearAt: escapeClearAtRef,
      showNotice: showComposerNotice,
    },
    ime: {
      composing: composingRef,
      suppressLineBreak: suppressImeLineBreakRef,
      newline: imeNewlineRef,
    },
    actions: {
      send,
      stop,
      clearAttachments,
      acceptSuggestion,
    },
  });
  // A dictation in flight owns the send disc even during a running turn, so
  // the take is sent into the turn instead of the press interrupting it.
  const stopOnly =
    dictation.dictationState === 'idle' &&
    !feedbackPending &&
    shouldStopComposerGeneration({
      turnBusy,
      text: draft,
      attachments,
    });
  // What the send disc needs of the draft: queued visualize feedback or any
  // sendable text/attachment. A boolean, so typing re-renders the disc only
  // when it flips.
  const sendable = feedbackPending || hasSendablePromptContent({ text: draft, attachments });
  // A live take turns the send disc into "finish and send".
  const voiceSend = dictation.dictationState === 'recording';
  voiceSubmitRef.current = (text, take) =>
    void send('', 'voice-submit', { ...take, draft: withTranscript(draftRef.current, text) }).finally(() =>
      take.settle(false)
    );

  const onTextareaChange = (event: React.ChangeEvent<HTMLTextAreaElement>) => {
    sampleKeystrokePaint(composerPaintSamplePending);
    const value = event.currentTarget.value;
    draftRef.current = value;
    setDraft(value);
    if (!composerFocused && document.activeElement === event.currentTarget) setComposerFocused(true);
    escapeClearAtRef.current = 0;
    clearNotice();
    if (!composingRef.current) {
      setCaretOffset(event.currentTarget.selectionStart);
      if (slash.dismissed) slash.setDismissed('');
      if (mention.dismissed) mention.setDismissed('');
      if (skillMention.dismissed) skillMention.setDismissed('');
      history.navigation.current = { index: -1, seed: '' };
    }
  };
  const onTextareaBlur = () => {
    composingRef.current = false;
    suppressImeLineBreakRef.current = false;
    setComposerFocused(false);
  };
  const onTextareaKeyDown = (event: React.KeyboardEvent<HTMLTextAreaElement>) => {
    const composing = isImeComposingEvent(event.nativeEvent, composingRef);
    const removeSkill = shouldRemoveSelectedSkill({
      selected: skillSelection.name,
      key: event.key,
      start: event.currentTarget.selectionStart,
      end: event.currentTarget.selectionEnd,
      composing,
      repeat: event.repeat,
      modified: event.ctrlKey || event.metaKey || event.altKey,
    });
    if (removeSkill) {
      event.preventDefault();
      event.stopPropagation();
      skillSelection.select('');
      return;
    }
    if (tags.handleKeyDown(event, composing)) return;
    onKeyDown(event);
  };
  const onTextareaPaste = (event: React.ClipboardEvent<HTMLTextAreaElement>) => {
    handleComposerPaste(event, { attachFiles, attachmentSequence, insertAttachment });
  };
  const focusTextareaFromForm = (event: React.MouseEvent<HTMLFormElement>) => {
    if (touchPrimaryPointer()) return;
    const target = event.target as HTMLElement;
    if (!target.closest('button, input, textarea, [role="listbox"]')) textarea.current?.focus();
  };
  const surfaceActive = useSurfaceActive();
  useNativeImagePaste(surfaceActive, attachFiles);
  const phone = useMobileRemoteSurface() && !roomMembers;
  const layoutKey = `${surfaceActive ? 1 : 0}:${bare ? 1 : 0}:${usageReadout ? 1 : 0}:${contextBar ? 1 : 0}:${identityScope}`;
  const oneLineOverflows = useOneLineOverflow(paletteAnchor, !phone && !roomMembers && !bare, layoutKey);
  const card = !roomMembers && (phone || oneLineOverflows);
  const modelControlProps: ComposerModelControlProps = {
    modelAside,
    agentMode,
    transitioning,
    commandBusy,
    paneActive,
    provider,
    model,
    effort,
    turnEffort,
    fast,
    fastCapable,
    effortAuto,
    modelParameters,
    contextPercent,
    contextTokens,
    sessionId,
    invokeResult,
    applySnapshot,
    onOpenSettings,
    onDraftModelSelection,
    onRoutePreferenceApplied,
    sessionChoices,
  };
  const handleInsertNow = useCallback(() => {
    void send('', 'form-submit');
  }, [send]);

  const handleRunAfterTask = useCallback(() => {
    const text = (textarea.current?.value ?? draftRef.current).trim();
    if (!text) return;
    setQueuedAfterTask(text);
    draftRef.current = '';
    setDraft('');
    showComposerNotice(t('Queued to run after this task'), 'info');
  }, [showComposerNotice]);

  useEffect(() => {
    if (turnBusy || !queuedAfterTask) return;
    const next = queuedAfterTask;
    setQueuedAfterTask(null);
    void send('', 'form-submit', {
      draft: next,
      settle: () => {},
      cancelled: () => false,
    });
  }, [turnBusy, queuedAfterTask, send]);

  const activeWaitingCommand = waitingCommand && waitingCommand.id !== dismissedWaitingId ? waitingCommand : null;

  const handleSendWaitingInput = useCallback(
    async (id: string, line: string) => {
      if (onSendWaitingCommandInput) {
        await onSendWaitingCommandInput(id, line);
        return;
      }
      await invokeResult(() =>
        window.easyhubDesktop?.invokeCapability?.({
          capability: 'sendShellInput' as never,
          args: [id, `${line}\n`],
          ...(sessionId ? { sessionId } : {}),
        })
      );
    },
    [invokeResult, onSendWaitingCommandInput, sessionId]
  );

  return (
    <>
      <ComposerBanners draggingFiles={draggingFiles} transitioning={transitioning} dropTarget={dropTargetRef.current} />
      {btw.card && <BtwCard card={btw.card} onClose={btw.close} onRetry={btw.retry} onFollowUp={btw.followUp} />}
      {activeWaitingCommand && (
        <ComposerWaitingCommandCard
          waiting={activeWaitingCommand}
          onSendLine={handleSendWaitingInput}
          onDismiss={setDismissedWaitingId}
        />
      )}
      {/* The phone's pickers line keeps its height after the first message,
          so the card below it never moves when the chat starts. */}
      {phone && !agentMode && <div className="composer-context-line">{contextBar}</div>}
      <form
        ref={paletteAnchor}
        className="composer"
        data-composer-session-id={sessionId || undefined}
        data-chat-mode={agentMode ? 'agent' : undefined}
        data-card={card ? '' : undefined}
        onSubmit={onSubmit}
        data-composer-palette-open={
          selector.open || slash.open || mention.open || skillMention.open ? 'true' : undefined
        }
        aria-busy={transitioning}
        onMouseDown={focusTextareaFromForm}
      >
        <ComposerPalettes
          anchor={paletteAnchor}
          selector={selector}
          slash={slash}
          mention={mention}
          skillMention={skillMention}
          askCandidates={askCandidates}
          tags={tags}
          draftRef={draftRef}
          setDraft={setDraft}
          textarea={textarea}
          onSendSlash={(usage) => void send(usage)}
          onAskMember={askMember}
          onSelectMention={selectMention}
          onSelectSkillMention={selectSkillMention}
          onOpenSettings={onOpenSettings}
        />
        {attachments.length > 0 && (
          <AttachmentChips
            attachments={attachments}
            onRemove={removeAttachment}
            onEdit={(attachment) => setEditingPasteId(attachment.id)}
            onError={setAttachmentError}
            onOpenFile={onOpenFile}
          />
        )}
        <ReplyQuoteBlocks sessionId={draftMode ? undefined : sessionId} />
        <VisualizeFeedbackCards sessionId={sessionId} />
        {editingPaste && (
          <ComposerPastedTextDialog
            anchor={textarea}
            text={editingPaste.data}
            onSave={(text) => updatePastedText(editingPaste, text)}
            onClose={() => setEditingPasteId(null)}
            returnFocus={() => textarea.current?.focus()}
          />
        )}
        {dictation.dictationState !== 'idle' && (
          <DictationOverlay
            state={dictation.dictationState}
            levelRef={dictation.dictationLevelRef}
            elapsedMs={dictation.recordingElapsedMs}
            onCancel={() => dictation.cancelDictation()}
          />
        )}
        {draftMode && !agentMode && !hasConversation && (
          <div className="composer-draft-title-row">
            <input
              type="text"
              className="composer-draft-title-input"
              data-draft-title-input=""
              value={effectiveDraftTitle}
              maxLength={120}
              disabled={transitioning}
              aria-label={t('Task title')}
              placeholder={t('Name this task (optional)')}
              onChange={(event) => setEffectiveDraftTitle(event.currentTarget.value)}
            />
          </div>
        )}
        <ComposerInputRow
          askTargets={askTargets}
          tags={tags}
          selectedSkillName={skillSelection.name}
          skillHighlightLayer={skillHighlight.layer}
          skillHighlightActive={skillHighlight.active}
          textarea={textarea}
          draft={draft}
          onTextareaChange={onTextareaChange}
          onFocus={() => setComposerFocused(true)}
          onBlur={onTextareaBlur}
          onPointerDown={() => {
            escapeClearAtRef.current = 0;
          }}
          onSelect={(event) => setCaretOffset(event.currentTarget.selectionStart)}
          onKeyDown={onTextareaKeyDown}
          onPaste={onTextareaPaste}
          placeholder={placeholder}
          suggestionText={suggestion.text}
          onAcceptSuggestion={() => {
            if (acceptSuggestion()) textarea.current?.focus();
          }}
          phone={phone}
          transitioning={transitioning}
          paletteId={palettes.paletteId}
          paletteOpen={slash.open || mention.open || skillMention.open}
          activeDescendant={palettes.activeDescendant}
        />
        <ComposerFooter
          attachAccept={ATTACHMENT_ACCEPT}
          fileInput={fileInput}
          onFilesChosen={(files) => void attachFiles(files)}
          textarea={textarea}
          paletteAnchor={paletteAnchor}
          recoveryScope={recoveryScope}
          projectScope={projectScope}
          goalDialogOpen={goalDialogOpen}
          setGoalDialogOpen={setGoalDialogOpen}
          addMenuRequest={addMenuRequest}
          roomMembers={roomMembers}
          onAskMember={agentMode ? tags.add : askMember}
          agentMode={agentMode}
          goalDisabled={goalDisabled}
          executeSlash={executeSlash}
          startGoal={startGoal}
          transitioning={transitioning}
          paneActive={paneActive}
          hasConversation={hasConversation}
          submitting={submitting}
          skillSelection={skillSelection}
          mention={mention}
          dictation={dictation}
          stopOnly={stopOnly}
          voiceSend={voiceSend}
          sendable={sendable && !sendBlocked}
          turnBusy={turnBusy}
          onInsertNow={handleInsertNow}
          onRunAfterTask={handleRunAfterTask}
          onStop={() => void stop()}
          sessionId={sessionId}
          onOpenSettings={onOpenSettings}
          modelControls={card && !bare ? <ComposerModelControls {...modelControlProps} /> : null}
        />
      </form>
      {!bare && (
        <ComposerModelLine
          {...modelControlProps}
          usageReadout={usageReadout}
          pickers={phone ? undefined : contextBar}
          room={Boolean(roomMembers)}
          card={card}
        />
      )}
      {offSkills.length > 0 && !agentMode && (
        <p className="composer-skill-status" role="status">
          {t('{{name}} skill is off, so it is sent as plain text. Turn it on in Settings → Skills.', {
            name: offSkills.join(', '),
          })}
        </p>
      )}
    </>
  );
});

export { OrchestrationModeSelect, WorkflowSelect } from './model-controls';
