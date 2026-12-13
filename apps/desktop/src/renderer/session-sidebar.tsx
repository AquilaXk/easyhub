import React, { useCallback, useEffect, useMemo, useRef, useState } from 'react';

import type { DesktopProjectSummary, DesktopSessionSummary } from '../shared/contract';
import type { AgentContact } from './agent-contacts-model';
import { agentContactMenuItems, agentRoomMenuItems } from './agent-profile-actions';
import { SIDEBAR_SECTION_PREFIX } from './bot-order-store';
import { t } from './i18n';
import { usePhoneSurfaceMarked } from './mobile-surface';
import type { NavigationSelection } from './nav-types';
import { ScmContextMenu } from './ScmContextMenu';
import { useScrollProgress } from './scroll-progress';
import { sessionAttentionOf, useSessionAttentionIndex } from './session-attention-index';
import type { ForkRowRole } from './session-fork-groups';
import {
  busyPromptOptions,
  useBulkArchiveActions,
  useBusyGuardedActions,
  useSessionEditor,
} from './session-sidebar/actions';
import { useSessionFolderDrop } from './session-sidebar/folder-drop';
import {
  SIDEBAR_SECTIONS,
  useProjectGroups,
  useSelectedSessionReveal,
  useSessionOrdering,
  useSessionPrefetch,
  useSidebarWidth,
} from './session-sidebar/layout-and-ordering';
import { type SidebarRoomRow, useSidebarAgents } from './session-sidebar-agents';
import { useSidebarMenus } from './session-sidebar-menus';
import {
  createRowReorderCache,
  renderSessionRow,
  type SessionRowContext,
  type SidebarSectionContext,
  sessionOrderMenuItems,
  sessionPanelHeader,
  sessionsSurface,
} from './session-sidebar-render';
import {
  nextSessionRowLimit,
  RECENT_SESSION_INITIAL_ROWS,
  useHeldDuringUserScroll,
  useSidebarListScroll,
} from './session-sidebar-scroll';
import {
  MAX_SIDEBAR_WIDTH,
  MIN_SIDEBAR_WIDTH,
  SidebarPanelHeaderSlot,
  sidebarResizeHandle,
} from './session-sidebar-sections';
import {
  useCustomOrderSync,
  useProjectFolderState,
  useSessionRowReorder,
  useSidebarBootSurface,
  useSidebarHiddenSections,
  useSidebarOpenState,
  useSidebarSessionFilter,
} from './session-sidebar-state';
import {
  PLACING_GROUPS,
  placeStatusSessions,
  restingRows,
  type SidebarStatusPlacement,
} from './session-sidebar-status-groups';
import { SettingsConfirmDialog } from './settings/capability-controls';
import { useSharedSidebarOrder } from './use-shared-sidebar-order';
import { useStableEvent } from './use-stable-event';

export { useSessionPrefetch } from './session-sidebar/layout-and-ordering';

const NO_PROJECTS: readonly DesktopProjectSummary[] = [];

interface SessionSidebarProps {
  open: boolean;
  /** Rail destination hosted in the panel area (Projects/Workflows/
   *  Schedules/Webhooks): while active it swaps in for the session list —
   *  the list stays mounted behind a hidden flag. */
  panelActive?: boolean;
  panelTitle?: string;
  panelTitleDragProps?: React.HTMLAttributes<HTMLSpanElement>;
  children?: React.ReactNode;
  sessions: DesktopSessionSummary[];
  sessionsReady: boolean;
  /** Registered projects: listed as folders in a Projects section above
   *  Recent; with none, the section is absent. */
  projects?: readonly DesktopProjectSummary[];
  /** + on a project section: a new task staged in that project ('' = none). */
  onNewProjectTask?(projectPath: string): void;
  /** Session menu: open beside the focused pane (the drag-to-split result). */
  onOpenSessionInSplit?(sessionId: string, title: string): void;
  /** Session menu: open the session, then its /inherit surface. */
  onInheritSession?(sessionId: string): void;
  /** Project folder menu actions. */
  onRenameProject?(projectPath: string, alias: string): void;
  onRevealProject?(projectPath: string): void;
  onOpenProjectSettings?(projectPath: string): void;
  /** Projects header ⋯ → Add project (opens the shared dialog). `onAdded`
   *  runs once with the path if that dialog ends in an added project. */
  onAddProject?(onAdded?: (projectPath: string) => void): void;
  /** Move a session into a project's sidebar folder ('' = no project).
   *  Membership only: the session's working directory never changes. */
  onMoveSessionToProject?(sessionId: string, projectPath: string): Promise<void>;
  /** Project just added through that dialog: its folder opens and scrolls into view. */
  revealedProject?: { path: string; nonce: number };
  workingSessionIds?: ReadonlySet<string>;
  unreadSessionIds?: ReadonlySet<string>;
  selection: NavigationSelection;
  onNewTask(): void;
  onPrefetchSession?(sessionId: string): Promise<boolean>;
  onResumeSession(sessionId: string): void;
  /** Opens an agent's chat on the Agents page. */
  onOpenAgent?(sessionId: string, title: string): void;
  onRenameSession(sessionId: string, title: string): Promise<void>;
  /** Archive: the row leaves Recent but the session file stays. */
  onArchiveSession(sessionId: string, archived: boolean): Promise<void>;
  /** Favorite: the row is pinned to the Favorites section above Recent. */
  onFavoriteSession(sessionId: string, favorite: boolean): Promise<void>;
  onDeleteSession(sessionId: string): Promise<void>;
}

export const SessionSidebar = React.memo(function SessionSidebar({
  open,
  panelActive = false,
  panelTitle = '',
  panelTitleDragProps,
  children,
  sessions: liveSessions,
  sessionsReady,
  projects = NO_PROJECTS,
  onNewProjectTask,
  onOpenSessionInSplit,
  onInheritSession,
  onRenameProject,
  onRevealProject,
  onOpenProjectSettings,
  onAddProject,
  onMoveSessionToProject,
  revealedProject,
  workingSessionIds,
  unreadSessionIds,
  selection,
  onNewTask,
  onPrefetchSession,
  onResumeSession,
  onOpenAgent,
  onRenameSession,
  onArchiveSession,
  onFavoriteSession,
  onDeleteSession,
}: SessionSidebarProps) {
  // Each rail destination owns its own sidebar shell. Auxiliary destinations
  // must not build duplicate session lists; once a shell has actually shown
  // Sessions, however, retain that list through panel switches and collapse.
  const sessionsMounted = useRef(!panelActive);
  if (!panelActive) sessionsMounted.current = true;
  const hasSessionSurface = sessionsMounted.current;
  const recentScrollerRef = useRef<HTMLDivElement | null>(null);
  const sidebarRef = useRef<HTMLElement | null>(null);
  const panelsScrollerRef = useRef<HTMLDivElement | null>(null);
  const phone = usePhoneSurfaceMarked();
  useScrollProgress(panelsScrollerRef, ':scope > .session-panel-header');
  useScrollProgress(recentScrollerRef, ':scope > .session-sidebar-top-fade', hasSessionSurface);
  // The catalog holds still under a reader's scroll: no re-sort or row move
  // lands until it ends (see useHeldDuringUserScroll).
  const sessions = useHeldDuringUserScroll(recentScrollerRef, liveSessions);
  const editor = useSessionEditor(sessions, onRenameSession);
  const attentionIndex = useSessionAttentionIndex();
  const { busyPrompt, setBusyPrompt, guardBusy, archiveSession, requestDelete } = useBusyGuardedActions({
    sessions,
    workingSessionIds,
    attentionIndex,
    editor,
    onArchiveSession,
    onDeleteSession,
  });
  const [panelActionSlot, setPanelActionSlot] = useState<HTMLDivElement | null>(null);
  const { sidebarWidth, resizeStart, updateSidebarWidth, finishSidebarResize } = useSidebarWidth();
  const { showAgents, updateShowAgents } = useSidebarSessionFilter();
  const { hiddenSections, toggleSectionHidden } = useSidebarHiddenSections();
  const agents = useSidebarAgents(
    sessions,
    unreadSessionIds,
    open && hasSessionSurface,
    onOpenAgent,
    attentionIndex.needsUser,
    attentionIndex.asking
  );
  const {
    allRows,
    orderPrefs,
    customOrders,
    activityFavoriteRows,
    favoriteRows,
    liveRows,
    rows,
    updateOrderPrefs,
    updateCustomOrders,
  } = useSessionOrdering(sessions, hasSessionSurface, showAgents, agents.contactHomeIds);
  const openState = useSidebarOpenState();
  const archivedRows = useMemo(() => allRows.filter((session) => session.archived), [allRows]);
  const attentionOf = (sessionId: string) =>
    sessionAttentionOf(attentionIndex, sessionId, {
      running: workingSessionIds?.has(sessionId) === true,
      unread: unreadSessionIds?.has(sessionId) === true,
    });
  const shownPlacingGroups = useMemo(
    () => new Set(PLACING_GROUPS.filter((group) => !hiddenSections.has(group))),
    [hiddenSections]
  );
  // The row being renamed stays in its group, so its editor is never remounted mid-word.
  const renamingIds = useMemo(
    () => new Set(editor.editingSessionId ? [editor.editingSessionId] : []),
    [editor.editingSessionId]
  );
  const statusPlacementRef = useRef<SidebarStatusPlacement | undefined>(undefined);
  statusPlacementRef.current = placeStatusSessions(
    liveRows,
    attentionOf,
    shownPlacingGroups,
    statusPlacementRef.current,
    renamingIds
  );
  // Like the catalog: a session changes group once the reader's scroll is over.
  const statusPlacement = useHeldDuringUserScroll(recentScrollerRef, statusPlacementRef.current);
  const rowsById = useMemo(() => new Map(allRows.map((session) => [session.id, session])), [allRows]);
  const statusRows = useCallback((ids: readonly string[]) => ids.flatMap((id) => rowsById.get(id) ?? []), [rowsById]);
  const needsRows = useMemo(() => statusRows(statusPlacement.needs), [statusRows, statusPlacement.needs]);
  const workingRows = useMemo(() => statusRows(statusPlacement.working), [statusRows, statusPlacement.working]);
  const [recentRowLimit, setRecentRowLimit] = useState(RECENT_SESSION_INITIAL_ROWS);
  const sectionOrder = useSharedSidebarOrder(
    SIDEBAR_SECTION_PREFIX,
    'easyhub:session-sidebar-section-order',
    SIDEBAR_SECTIONS,
    { dropAnchor: ':scope > .sidebar-category-header', placeNewAtDefault: true }
  );
  const folders = useProjectFolderState();
  const { activityProjectGroups, projectOrder, projectGroups, projectOrders } = useProjectGroups({
    allRows,
    projects,
    revealedProject,
    orderPrefs,
    customOrders,
    updateProjectOpen: folders.updateProjectOpen,
    statusPlacement,
  });
  const {
    sessionGroupKeys,
    moveSession,
    sessionDrop,
    favoriteDrop,
    recentDrop,
    gapDrop,
    setDraggedSession,
    setSessionDropKey,
  } = useSessionFolderDrop(
    activityProjectGroups,
    onMoveSessionToProject,
    folders.updateProjectOpen,
    allRows,
    onFavoriteSession
  );
  useCustomOrderSync({
    sessionsReady,
    orderPrefs,
    activityFavoriteRows,
    liveRows,
    activityProjectGroups,
    updateCustomOrders,
  });
  // 최근 leaves a project's sessions to its folder, unless the folders are hidden.
  const projectsShown = !hiddenSections.has('projects');
  const recentRows = useMemo(
    () => restingRows(rows, statusPlacement, projectsShown ? sessionGroupKeys : undefined),
    [rows, statusPlacement, projectsShown, sessionGroupKeys]
  );
  useSelectedSessionReveal({
    selectedId: selection.kind === 'session' ? selection.id : '',
    statusPlacement,
    recentRows,
    projectGroups,
    openSection: openState.openSection,
    updateProjectOpen: folders.updateProjectOpen,
    revealProjectRows: folders.revealProjectRows,
  });
  // The phone warms the sessions most likely opened next: those asking for
  // the user, then the running ones, then the newest quiet ones.
  const likelyRows = useMemo(
    () => [...needsRows, ...workingRows, ...restingRows(liveRows, statusPlacement)].slice(0, 2),
    [needsRows, workingRows, liveRows, statusPlacement]
  );
  const [archivedRowLimit, setArchivedRowLimit] = useState(RECENT_SESSION_INITIAL_ROWS);
  const bulk = useBulkArchiveActions(archivedRows, onArchiveSession, archiveSession, onDeleteSession, guardBusy);
  useEffect(() => {
    if (selection.kind !== 'session') return;
    const selectedIndex = recentRows.findIndex((session) => session.id === selection.id);
    if (selectedIndex < recentRowLimit) return;
    setRecentRowLimit(selectedIndex + 1);
  }, [recentRowLimit, recentRows, selection]);
  const revealMoreRecentRows = useCallback(
    (wanted: number) => {
      setRecentRowLimit((current) => nextSessionRowLimit(current, wanted, recentRows.length));
    },
    [recentRows.length]
  );
  const visibleRecentRows = recentRows.slice(0, recentRowLimit);
  const sessionReorder = useSessionRowReorder({
    favoriteRows,
    recentRows,
    recentOrder: rows,
    visibleRecentRowCount: visibleRecentRows.length,
    projectGroups,
    projectOrders,
    projectRowLimits: folders.projectRowLimits,
    projectOpen: folders.projectOpen,
    orderPrefs,
    updateOrderPrefs,
    updateCustomOrders,
  });
  const {
    recentSentinelRef,
    hasMoreRecentRows,
    archivedSentinelRef,
    visibleArchivedRows,
    hasMoreArchivedRows,
    handleRecentScroll,
  } = useSidebarListScroll({
    scrollerRef: recentScrollerRef,
    open,
    panelActive,
    selection,
    rows: recentRows,
    visibleRecentRowCount: visibleRecentRows.length,
    revealMoreRecentRows,
    recentOpen: openState.recentOpen,
    agentsOpen: openState.agentsOpen,
    favoritesOpen: openState.favoritesOpen,
    needsOpen: openState.needsOpen,
    workingOpen: openState.workingOpen,
    hiddenSections,
    archivedOpen: openState.archivedOpen,
    archivedRows,
    archivedRowLimit,
    setArchivedRowLimit,
    allRows,
    projectOpen: folders.projectOpen,
    projectGroups,
    projectRowLimits: folders.projectRowLimits,
    sectionOrder,
    statusPlacement,
  });
  useSidebarBootSurface(open, sessionsReady);
  const requestPrefetch = useSessionPrefetch(onPrefetchSession, open, sessionsReady, likelyRows);
  const {
    contextMenu,
    menuOriginId,
    closeContextMenu,
    openSessionMenu,
    openProjectMenu,
    openMenu,
    projectRenameEditor,
  } = useSidebarMenus({
    onResumeSession,
    onOpenSessionInSplit,
    onInheritSession,
    onArchiveSession: archiveSession,
    onFavoriteSession,
    onMoveSessionToProject,
    onAddProject,
    openSessionEditor: editor.openSessionEditor,
    closeSessionEditor: editor.closeSessionEditor,
    requestDelete,
    sessionGroupKeys,
    projectGroups,
    moveSession,
    projectOpen: folders.projectOpen,
    onNewProjectTask,
    onNewTask,
    toggleProject: folders.toggleProject,
    onRevealProject,
    onRenameProject,
    onOpenProjectSettings,
  });
  // A bot row: the 봇 page's own contact menu (프로필 보기, 목록에서 숨기기).
  const openAgentMenu = useStableEvent((contact: AgentContact, point: { x: number; y: number }) =>
    openMenu({
      label: t('Actions for {{title}}', { title: contact.name }),
      ...point,
      items: agentContactMenuItems(
        contact,
        {
          onOpen: (row) => void agents.openAgent(row),
          onProfile: agents.openAgentProfile,
        },
        {},
        'sidebar'
      ),
    })
  );
  // A group room row: the room panel's own actions (agentRoomMenuItems).
  const openRoomMenu = useStableEvent((row: SidebarRoomRow, point: { x: number; y: number }) =>
    openMenu({
      label: t('Actions for {{title}}', { title: row.name }),
      ...point,
      items: agentRoomMenuItems(row.room),
    })
  );
  const [rowReorders] = useState(createRowReorderCache);
  const rowContext: SessionRowContext = {
    rowReorders,
    selection,
    workingSessionIds,
    attentionOf,
    editor,
    sessionReorder,
    requestPrefetch,
    onResumeSession,
    onDeleteSession,
    requestDelete,
    onArchiveSession: archiveSession,
    onFavoriteSession,
    openSessionMenu,
    onToggleFork: openState.toggleFork,
    setDraggedSession,
    setSessionDropKey,
  };
  const renderOrderedRow = (session: DesktopSessionSummary, listKey?: string, fork?: ForkRowRole) =>
    renderSessionRow(session, listKey, rowContext, fork);
  const selectedId = selection.kind === 'session' ? selection.id : '';
  const pinnedSessionIds = useMemo(
    () =>
      new Set(
        [
          selectedId,
          editor.editingSessionId,
          editor.confirmingSessionId,
          editor.deletingSessionId,
          menuOriginId,
        ].filter(Boolean)
      ),
    [selectedId, editor.editingSessionId, editor.confirmingSessionId, editor.deletingSessionId, menuOriginId]
  );
  const sectionContext: SidebarSectionContext = {
    agentContacts: agents.contacts,
    agentRooms: agents.rooms,
    onOpenRoom: agents.openRoom,
    selection,
    onOpenAgent: agents.openAgent,
    onOpenAgentMenu: openAgentMenu,
    onOpenRoomMenu: openRoomMenu,
    sectionOrder,
    openState,
    folders,
    favoriteRows,
    needsRows,
    workingRows,
    rows: recentRows,
    visibleRecentRows,
    hasMoreRecentRows,
    recentSentinelRef,
    projectGroups,
    projectOrder,
    sessionDrop,
    favoriteDrop,
    recentDrop,
    gapDrop,
    archivedRows,
    visibleArchivedRows,
    hasMoreArchivedRows,
    archivedSentinelRef,
    setArchivedRowLimit,
    ...bulk,
    scrollerRef: recentScrollerRef,
    pinnedSessionIds,
    openProjectMenu,
    projectRenameEditor,
    renderOrderedRow,
    sessionsReady,
    attentionOf,
    onNewProjectTask,
    onNewTask,
  };
  const displayedSidebarWidth = resizeStart.current?.pendingWidth ?? sidebarWidth;
  return (
    <aside
      id="session-sidebar"
      ref={sidebarRef}
      className={`sidebar session-sidebar ${open ? 'open' : ''}`}
      data-state={open ? 'open' : 'closed'}
      inert={phone ? undefined : !open}
      aria-hidden={!open}
      aria-label={t('Session manager')}
      style={
        {
          '--session-sidebar-width': `${displayedSidebarWidth}px`,
          '--session-sidebar-min-width': `${MIN_SIDEBAR_WIDTH}px`,
          '--session-sidebar-max-width': `${MAX_SIDEBAR_WIDTH}px`,
          maxWidth: open ? MAX_SIDEBAR_WIDTH : 0,
          /* Full-responsive shell: the open rail yields between its preferred
           width and the 252px floor before the workbench ever scrolls. */
          flexShrink: open ? 1 : 0,
        } as React.CSSProperties
      }
    >
      {sessionPanelHeader({
        panelActive,
        panelTitle,
        panelTitleDragProps,
        setPanelActionSlot,
        orderMenuItems: sessionOrderMenuItems(
          orderPrefs,
          updateOrderPrefs,
          showAgents,
          updateShowAgents,
          hiddenSections,
          toggleSectionHidden,
          onAddProject && (() => onAddProject())
        ),
        onNewTask,
      })}
      {hasSessionSurface &&
        sessionsSurface({
          panelActive,
          scrollerRef: recentScrollerRef,
          onScroll: handleRecentScroll,
          sectionIds: sectionOrder.orderedIds,
          hiddenSections,
          sectionContext,
        })}
      {/* Rail destinations render here as compact visible lists; their
          editors open as popup dialogs portaled above the workspace. */}
      <div
        ref={panelsScrollerRef}
        className="session-sidebar-scroll session-sidebar-panels session-sidebar-surface"
        data-surface-active={panelActive ? 'true' : 'false'}
        inert={panelActive ? undefined : true}
        aria-hidden={panelActive ? undefined : true}
      >
        <SidebarPanelHeaderSlot.Provider value={panelActionSlot}>{children}</SidebarPanelHeaderSlot.Provider>
      </div>
      <ScmContextMenu state={contextMenu} onClose={closeContextMenu} />
      {busyPrompt && (
        <SettingsConfirmDialog portal options={busyPromptOptions(busyPrompt)} onClose={() => setBusyPrompt(null)} />
      )}
      {sidebarResizeHandle({
        width: displayedSidebarWidth,
        sidebarWidth,
        resizeStart,
        updateSidebarWidth,
        onFinishResize: finishSidebarResize,
      })}
    </aside>
  );
});
