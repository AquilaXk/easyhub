import { type ReactNode, useCallback, useEffect, useMemo, useReducer, useRef } from 'react';
import { roomIdOfSession } from '../shared/desktop-runtime/runtime/agent/orchestrator/session/agent-room.mjs';
import { useAgentRoom } from './agent-room-store';
import { MarkdownMentionNamesContext } from './markdown-mentions';
import { collapseSelectionOnPress, JumpToLatestButton } from './conversation-support';
import { ConversationOutline } from './ConversationOutline';
import { t } from './i18n';
import { ImageCheckStatus } from './ImageRefusalActions';
import {
  MarkdownOpenFileContext,
  MarkdownOpenFolderContext,
  MarkdownProjectContext,
  MarkdownSessionContext,
} from './MarkdownLink';
import { ReplySelectionMenu } from './ReplySelectionMenu';
import { TranscriptFindBar } from './TranscriptFindBar';
import { TranscriptDevicesContext, TranscriptViewerDeviceContext } from './transcript-row';
import type { TranscriptRowModel } from './transcript-rows';
import { projectReplyStyleRows, useReplyStyle } from './transcript-reply-style-preference';
import { useTranscriptWidth } from './transcript-width-preference';
import {
  centerSearchMatchInViewport,
  clearTranscriptSearchHighlight,
  findTranscriptMatches,
  isTranscriptFindShortcut,
  reduceTranscriptSearch,
  TranscriptSearchContext,
  type TranscriptSearchContextValue,
  type TranscriptSearchState,
} from './transcript-search';
import { useScrollProgress } from './scroll-progress';
import { TranscriptList } from './TranscriptList';
import { createDrawnTurnChanges } from './turn-changes-model';
import {
  TurnCardsDrawnContext,
  TurnCardsWithheldContext,
  TurnChangesContext,
  TurnRowsContext,
  type TurnChangesSurface,
} from './TurnChangesCard';
import { TrailingTurnKeyContext, trailingOpenTurnKey } from './transcript-visualize-card';
import type { ConversationTimeline } from './use-conversation-timeline';
import type { ConversationTranscriptSource } from './use-conversation-transcript-source';
import type { ConversationViewport } from './use-conversation-viewport';
import { transcriptHistoryLead } from './use-transcript-history';
import { BrandTile } from './WorkspaceEmptyState';

type OpenFile = (project: string, rel: string, line?: number, accessToken?: string, column?: number) => void;
type OpenFolder = (project: string, rel: string) => void;

/** An empty draft carries only the centered brand watermark; sessions and
 *  transitions never show it. */
function conversationShowsWelcome({
  draftMode,
  routeSessionId,
  activeProjectPath,
  itemCount,
  pendingPromptCount,
  streaming,
  transitioning,
  visibleWarmPaintHandoff,
}: {
  draftMode: boolean;
  routeSessionId: string;
  activeProjectPath: string;
  itemCount: number;
  pendingPromptCount: number;
  streaming: boolean;
  transitioning: boolean;
  visibleWarmPaintHandoff: boolean;
}): boolean {
  if (visibleWarmPaintHandoff) return true;
  return (
    (draftMode || (!routeSessionId && Boolean(activeProjectPath))) &&
    itemCount === 0 &&
    pendingPromptCount === 0 &&
    !streaming &&
    !transitioning
  );
}

function welcomeWatermark(visibleWarmPaintHandoff: boolean) {
  return (
    <div
      className={`thread-welcome thread-welcome-task${visibleWarmPaintHandoff ? ' thread-welcome-paint-handoff' : ''}`}
      aria-hidden="true"
    >
      <span className="welcome-logo">
        <BrandTile crop />
      </span>
    </div>
  );
}

/** The contexts every transcript row and file link reads. */
function TranscriptRowContexts({
  project,
  sessionId,
  openFile,
  openFolder,
  multiDevice,
  viewerDevice,
  turnChangesSurface,
  rows,
  children,
}: {
  project: string;
  sessionId: string;
  openFile?: OpenFile;
  openFolder?: OpenFolder;
  multiDevice: boolean;
  viewerDevice: string | null;
  turnChangesSurface: TurnChangesSurface | null;
  /** The transcript's rows: a turn's changes card reads its turn's own records from them. */
  rows: readonly TranscriptRowModel[];
  children: ReactNode;
}) {
  const shownRows = useRef(rows);
  shownRows.current = rows;
  const rowsOf = useCallback(() => shownRows.current, []);
  const trailingTurnKey = useMemo(() => trailingOpenTurnKey(rows), [rows]);
  // biome-ignore lint/correctness/useExhaustiveDependencies: one set per session shown
  const withheldCards = useMemo(() => new Set<string>(), [sessionId]);
  // biome-ignore lint/correctness/useExhaustiveDependencies: one record per session shown
  const drawnCards = useMemo(createDrawnTurnChanges, [sessionId]);
  const room = useAgentRoom(sessionId);
  const inRoom = room !== null;
  const memberNames = room?.memberNames;
  const mentionNames = useMemo(() => (inRoom ? Object.values(memberNames ?? {}) : null), [inRoom, memberNames]);
  return (
    <MarkdownProjectContext.Provider value={project}>
      <MarkdownSessionContext.Provider value={sessionId}>
        <MarkdownMentionNamesContext.Provider value={mentionNames}>
          <MarkdownOpenFileContext.Provider value={openFile ?? null}>
            <MarkdownOpenFolderContext.Provider value={openFolder ?? null}>
              <TranscriptDevicesContext.Provider value={multiDevice}>
                <TranscriptViewerDeviceContext.Provider value={viewerDevice}>
                  <TurnChangesContext.Provider value={turnChangesSurface}>
                    <TurnRowsContext.Provider value={rowsOf}>
                      <TrailingTurnKeyContext.Provider value={trailingTurnKey}>
                        <TurnCardsWithheldContext.Provider value={withheldCards}>
                          <TurnCardsDrawnContext.Provider value={drawnCards}>{children}</TurnCardsDrawnContext.Provider>
                        </TurnCardsWithheldContext.Provider>
                      </TrailingTurnKeyContext.Provider>
                    </TurnRowsContext.Provider>
                  </TurnChangesContext.Provider>
                </TranscriptViewerDeviceContext.Provider>
              </TranscriptDevicesContext.Provider>
            </MarkdownOpenFolderContext.Provider>
          </MarkdownOpenFileContext.Provider>
        </MarkdownMentionNamesContext.Provider>
      </MarkdownSessionContext.Provider>
    </MarkdownProjectContext.Provider>
  );
}

/** The scrollable transcript log: welcome watermark, the virtual timeline and
 *  the jump-to-latest control. */
export function ConversationTranscript({
  view,
  source,
  timeline,
  links,
  sessionKey,
  busy,
  draftMode,
  routeSessionId,
  activeProjectPath,
  transitioning,
  pendingPromptCount,
  visibleWarmPaintHandoff,
  project,
  multiDevice,
  viewerDevice,
  renderRow,
  itemCount,
  cover,
  intro,
  agentMode = false,
}: {
  /** An agent chat: its rows learn their estimated heights apart from coding's. */
  agentMode?: boolean;
  /** Agent mode: the contact's profile a chat with no messages yet shows. */
  intro?: ReactNode;
  view: Pick<
    ConversationViewport,
    'viewport' | 'content' | 'follow' | 'setTranscriptAnchorBottomRef' | 'scrollToEndRef' | 'scrollToRowRef'
  >;
  source: Pick<
    ConversationTranscriptSource,
    | 'requestEarlierTranscript'
    | 'requestLaterTranscript'
    | 'transcriptHistoryActive'
    | 'transcriptIdentity'
    | 'activeStreamingTail'
  >;
  timeline: Pick<
    ConversationTimeline,
    | 'transcriptRows'
    | 'transcriptRevealed'
    | 'transcriptListShown'
    | 'jumpToLatest'
    | 'shouldAnchorTranscriptBottom'
    | 'reportTranscriptReader'
  >;
  links: { openFile?: OpenFile; openFolder?: OpenFolder; turnChangesSurface: TurnChangesSurface | null };
  sessionKey: string;
  busy: boolean;
  draftMode: boolean;
  routeSessionId: string;
  activeProjectPath: string;
  transitioning: boolean;
  pendingPromptCount: number;
  visibleWarmPaintHandoff: boolean;
  project: string;
  multiDevice: boolean;
  viewerDevice: string | null;
  renderRow: (row: TranscriptRowModel, index: number, rows: readonly TranscriptRowModel[]) => ReactNode;
  itemCount: number;
  /** Loading cover over the viewport alone (never the composer dock). */
  cover?: ReactNode;
}) {
  const { viewport, content, follow, scrollToRowRef } = view;
  const replyStyle = useReplyStyle();
  const conversationWidth = useTranscriptWidth();
  const displayRows = useMemo(
    () => projectReplyStyleRows(timeline.transcriptRows, agentMode ? 'full' : replyStyle),
    [timeline.transcriptRows, agentMode, replyStyle]
  );
  const [searchState, dispatchSearch] = useReducer(reduceTranscriptSearch, { kind: 'closed' } as TranscriptSearchState);
  const findInputRef = useRef<HTMLInputElement | null>(null);
  const preSearchFocusRef = useRef<HTMLElement | null>(null);
  const searchOpen = searchState.kind === 'open';
  const searchQuery = searchOpen ? searchState.query : '';
  const searchCaseSensitive = searchOpen ? searchState.caseSensitive : false;
  const searchSessionId = draftMode ? '' : routeSessionId;
  const searchMatches = useMemo(
    () =>
      searchOpen && searchQuery.trim()
        ? findTranscriptMatches(displayRows, searchQuery, {
            sessionId: searchSessionId,
            caseSensitive: searchCaseSensitive,
          })
        : [],
    [searchOpen, searchQuery, displayRows, searchSessionId, searchCaseSensitive]
  );
  const activeSearchIndex =
    searchOpen && searchMatches.length > 0 ? Math.min(searchState.activeMatchIndex, searchMatches.length - 1) : 0;
  const activeSearchMatch = searchOpen && searchMatches.length > 0 ? (searchMatches[activeSearchIndex] ?? null) : null;
  const reasoningRowKeysWithMatches = useMemo(() => {
    if (!searchOpen || searchMatches.length === 0) return new Set<string>();
    const keys = new Set<string>();
    for (const match of searchMatches) {
      if (match.source === 'reasoning') keys.add(match.rowKey);
    }
    return keys;
  }, [searchOpen, searchMatches]);
  const searchContextValue = useMemo<TranscriptSearchContextValue>(
    () => ({
      query: searchQuery,
      caseSensitive: searchCaseSensitive,
      activeMatch: activeSearchMatch,
      reasoningRowKeysWithMatches,
    }),
    [searchQuery, searchCaseSensitive, activeSearchMatch, reasoningRowKeysWithMatches]
  );

  const closeSearch = useCallback(() => {
    clearTranscriptSearchHighlight();
    dispatchSearch({ type: 'close' });
    const previous = preSearchFocusRef.current;
    preSearchFocusRef.current = null;
    if (previous?.isConnected) {
      previous.focus({ preventScroll: true });
    } else {
      viewport.current?.focus({ preventScroll: true });
    }
  }, [viewport]);

  // Reset search highlight cleanly on unmount or session switch.
  // biome-ignore lint/correctness/useExhaustiveDependencies: sessionKey is the intentional reset trigger.
  useEffect(() => () => clearTranscriptSearchHighlight(), [sessionKey]);

  // Ctrl+F / Cmd+F opens in-conversation search when focus sits in this conversation.
  useEffect(() => {
    const viewportEl = viewport.current;
    const scopeEl = viewportEl?.closest<HTMLElement>('.conversation') ?? viewportEl;
    if (!scopeEl) return undefined;
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.defaultPrevented || event.isComposing) return;
      if (!isTranscriptFindShortcut(event)) return;
      const target = event.target as HTMLElement | null;
      // Leave embedded code/rich-markdown editors to their own find widget.
      if (target?.closest?.('.monaco-editor, .rich-markdown-editor')) return;
      event.preventDefault();
      event.stopPropagation();
      if (!searchOpen && document.activeElement instanceof HTMLElement) {
        preSearchFocusRef.current = document.activeElement;
      }
      dispatchSearch({ type: 'open' });
      if (searchOpen && findInputRef.current) {
        findInputRef.current.focus({ preventScroll: true });
        findInputRef.current.select();
      }
    };
    scopeEl.addEventListener('keydown', onKeyDown, true);
    return () => scopeEl.removeEventListener('keydown', onKeyDown, true);
  }, [searchOpen, viewport]);

  // Center the active match vertically in the viewport (mounting its row and
  // allowing folded reasoning to expand first when needed).
  useEffect(() => {
    if (!searchOpen || !activeSearchMatch) {
      clearTranscriptSearchHighlight();
      return undefined;
    }
    follow.pause();
    scrollToRowRef.current(activeSearchMatch.rowIndex);
    let cancelled = false;
    let frame1 = 0;
    let frame2 = 0;
    const align = () => {
      if (cancelled) return;
      centerSearchMatchInViewport(viewport.current, activeSearchMatch, searchQuery, searchCaseSensitive);
    };
    if (typeof window.requestAnimationFrame === 'function') {
      frame1 = window.requestAnimationFrame(() => {
        align();
        // Second frame catches newly expanded folded reasoning or re-measured long replies.
        frame2 = window.requestAnimationFrame(align);
      });
    } else {
      align();
    }
    return () => {
      cancelled = true;
      if (frame1) window.cancelAnimationFrame(frame1);
      if (frame2) window.cancelAnimationFrame(frame2);
    };
  }, [searchOpen, activeSearchMatch, searchQuery, searchCaseSensitive, follow, scrollToRowRef, viewport]);

  const jumpToOutlineRow = useCallback(
    (rowIndex: number) => {
      follow.pause();
      scrollToRowRef.current(rowIndex);
    },
    [follow, scrollToRowRef]
  );
  useScrollProgress(viewport, ':scope > .transcript-scroll-fade');
  const { requestEarlierTranscript, requestLaterTranscript, transcriptHistoryActive } = source;
  const revealed = timeline.transcriptRevealed;
  const agentSurface = roomIdOfSession(routeSessionId) ? 'room' : 'agent';
  const showWelcome = conversationShowsWelcome({
    draftMode,
    routeSessionId,
    activeProjectPath,
    itemCount,
    pendingPromptCount,
    streaming: Boolean(source.activeStreamingTail),
    transitioning,
    visibleWarmPaintHandoff,
  });
  return (
    <div className="transcript-shell" data-conversation-width={conversationWidth}>
      {/* The top scroll fade (12-transcript.css). A real hidden element, not
        the shell's ::before: its scroll-driven opacity restyles it on every
        scroll frame, and a pseudo-element's restyle made Chromium's
        accessibility tree re-serialize the whole shell — every transcript row
        — each update (~100 ms tasks on a phone while a followed reply grew). */}
      <div className="transcript-scroll-fade" aria-hidden="true" />
      <div
        className="transcript"
        ref={viewport}
        role="log"
        aria-label={t('Conversation transcript')}
        style={revealed ? undefined : { visibility: 'hidden' }}
        data-session-key={sessionKey}
        data-conversation-width={conversationWidth}
        data-following={follow.following ? 'true' : 'false'}
        aria-live="polite"
        aria-relevant="additions"
        aria-atomic="false"
        aria-busy={busy}
        // biome-ignore lint/a11y/noNoninteractiveTabindex: the scrollable log must take focus for keyboard paging.
        tabIndex={0}
        onDragStartCapture={(event) => event.preventDefault()}
        onMouseDownCapture={collapseSelectionOnPress}
        onScroll={(event) => {
          follow.handleScroll();
          if (timeline.reportTranscriptReader) {
            timeline.reportTranscriptReader();
            return;
          }
          const element = event.currentTarget;
          const lead = transcriptHistoryLead(element.clientHeight);
          if (element.scrollTop <= lead) requestEarlierTranscript();
          // A history window pages newer rows back in as the reader nears its bottom.
          else if (transcriptHistoryActive && element.scrollHeight - element.clientHeight - element.scrollTop <= lead) {
            requestLaterTranscript();
          }
        }}
        onWheel={follow.handleWheel}
        onPointerDown={follow.handlePointerDown}
        onPointerUp={follow.handlePointerUp}
        onPointerCancel={follow.handlePointerUp}
        onTouchStart={follow.handleTouchStart}
        onTouchMove={follow.handleTouchMove}
        onTouchEnd={follow.handleTouchEnd}
        onTouchCancel={follow.handleTouchEnd}
        onClick={follow.handleInteraction}
        onKeyDown={follow.handleKeyDown}
      >
        <div className="thread">
          {showWelcome && welcomeWatermark(visibleWarmPaintHandoff)}
          {intro &&
            itemCount === 0 &&
            pendingPromptCount === 0 &&
            !source.activeStreamingTail &&
            !transitioning &&
            intro}
          {/* ONE mount per session, always with the real rows: a placeholder
            shell mounted first made the virtual core resolve its end anchor
            against an empty list and again on the 0 -> N row swap — the
            visible up/down bounce on entering a session. */}
          <TranscriptSearchContext.Provider value={searchContextValue}>
            <TranscriptRowContexts
              project={project}
              sessionId={draftMode ? '' : routeSessionId}
              openFile={links.openFile}
              openFolder={links.openFolder}
              multiDevice={multiDevice}
              viewerDevice={viewerDevice}
              turnChangesSurface={links.turnChangesSurface}
              rows={displayRows}
            >
              {timeline.transcriptListShown && (
                <TranscriptList
                  key={source.transcriptIdentity.current}
                  sessionKey={sessionKey}
                  rows={displayRows}
                  viewport={viewport}
                  content={content}
                  shouldAnchorBottom={timeline.shouldAnchorTranscriptBottom}
                  markProgrammaticScroll={follow.markProgrammaticScroll}
                  hasScrollGesture={follow.hasScrollGesture}
                  hasTouchScroll={follow.holdsScrollCorrections}
                  touchHoldsCorrections={follow.touchHoldsCorrections}
                  onSelectionAutoScroll={follow.handleSelectionAutoScroll}
                  onSelectionHold={follow.handleSelectionHold}
                  setAnchorBottomRef={view.setTranscriptAnchorBottomRef}
                  scrollToEndRef={view.scrollToEndRef}
                  scrollToRowRef={scrollToRowRef}
                  renderRow={renderRow}
                  surface={agentMode ? agentSurface : 'coding'}
                  conversationWidth={conversationWidth}
                />
              )}
            </TranscriptRowContexts>
          </TranscriptSearchContext.Provider>
          {!draftMode && routeSessionId && <ImageCheckStatus key={routeSessionId} sessionId={routeSessionId} />}
        </div>
      </div>
      {!draftMode && routeSessionId && (
        <ReplySelectionMenu key={routeSessionId} viewport={viewport} sessionId={routeSessionId} sideChat={!agentMode} />
      )}
      <TranscriptFindBar
        open={searchOpen}
        query={searchQuery}
        caseSensitive={searchCaseSensitive}
        activeIndex={activeSearchIndex}
        totalMatches={searchMatches.length}
        inputRef={findInputRef}
        onQueryChange={(next) => dispatchSearch({ type: 'set-query', query: next })}
        onToggleCase={() => dispatchSearch({ type: 'toggle-case' })}
        onNext={() => dispatchSearch({ type: 'step', delta: 1, totalMatches: searchMatches.length })}
        onPrev={() => dispatchSearch({ type: 'step', delta: -1, totalMatches: searchMatches.length })}
        onClose={closeSearch}
      />
      {!draftMode && (
        <ConversationOutline
          rows={displayRows}
          viewport={viewport}
          revealed={revealed}
          onJumpToRow={jumpToOutlineRow}
        />
      )}
      {itemCount > 0 && <JumpToLatestButton visible={follow.showJump} onJump={timeline.jumpToLatest} />}
      {cover}
    </div>
  );
}
