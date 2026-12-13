import { useCallback, useEffect, useMemo, useRef, useState } from 'react';

import type { DesktopProjectSummary, DesktopSessionSummary } from '../../shared/contract';
import { SIDEBAR_PROJECT_PREFIX } from '../bot-order-store';
import { isMobileDeviceSurface } from '../mobile-surface';
import { projectIdentity } from '../project-catalog-cache';
import { groupForkRows } from '../session-fork-groups';
import {
  applySessionOrder,
  type CustomSessionOrders,
  readCustomOrders,
  readOrderPrefs,
  type SessionOrderPrefs,
  writeCustomOrders,
  writeOrderPrefs,
} from '../session-order';
import { projectSessionOrdering, rowsOfIds, type SessionOrderingProjection } from '../session-sidebar-ordering';
import {
  clampSidebarWidth,
  groupProjectSessions,
  type ProjectSessionGroup,
  persistSidebarWidth,
  projectBranchKey,
  type SidebarResizeStart,
  splitBranchRows,
  storedSidebarWidth,
} from '../session-sidebar-sections';
import { restingRows, type SidebarStatusPlacement } from '../session-sidebar-status-groups';
import { type OpenMap, withOpen } from '../sidebar-open-state';
import { useSharedSidebarOrder } from '../use-shared-sidebar-order';

/** Default top-to-bottom order of the session categories; the user can drag
 *  any heading to reorder them. */
export const SIDEBAR_SECTIONS = ['agents', 'favorites', 'needs', 'working', 'recent', 'projects', 'archived'] as const;

/** The sidebar's width: persisted, clamped, and flushed on pagehide mid-drag. */
export function useSidebarWidth() {
  const [sidebarWidth, setSidebarWidth] = useState(storedSidebarWidth);
  const resizeStart = useRef<SidebarResizeStart | null>(null);
  const updateSidebarWidth = useCallback((value: number) => {
    const next = clampSidebarWidth(value);
    setSidebarWidth(next);
    persistSidebarWidth(next);
  }, []);
  useEffect(() => {
    const flushPendingWidth = () => {
      const pendingWidth = resizeStart.current?.pendingWidth;
      if (pendingWidth === undefined) return;
      persistSidebarWidth(clampSidebarWidth(pendingWidth));
    };
    window.addEventListener('pagehide', flushPendingWidth);
    return () => window.removeEventListener('pagehide', flushPendingWidth);
  }, []);
  const finishSidebarResize = useCallback(() => {
    const pendingWidth = resizeStart.current?.pendingWidth;
    resizeStart.current = null;
    document.body.classList.remove('session-sidebar-resizing');
    if (pendingWidth !== undefined && pendingWidth !== sidebarWidth) {
      updateSidebarWidth(pendingWidth);
    }
  }, [sidebarWidth, updateSidebarWidth]);
  useEffect(() => () => document.body.classList.remove('session-sidebar-resizing'), []);
  return { sidebarWidth, resizeStart, updateSidebarWidth, finishSidebarResize };
}

/** Warms the first of `likelyRows` (the sessions most likely opened next)
 *  during idle time; returns the per-row prefetch request. */
export function useSessionPrefetch(
  onPrefetchSession: ((sessionId: string) => Promise<boolean>) | undefined,
  open: boolean,
  sessionsReady: boolean,
  likelyRows: readonly DesktopSessionSummary[]
) {
  // Every press or focus asks again: the shared read and its caches dedupe
  // what is held or in flight, and a failed or outdated one is made anew.
  const requestPrefetch = useCallback(
    (sessionId: string) => {
      void onPrefetchSession?.(sessionId).catch(() => undefined);
    },
    [onPrefetchSession]
  );
  useEffect(() => {
    if (!open || !sessionsReady || !onPrefetchSession) return undefined;
    if (!isMobileDeviceSurface()) return undefined;
    const sessionIds = likelyRows.slice(0, 2).map((session) => session.id);
    if (sessionIds.length === 0) return undefined;
    const host = window as typeof window & {
      requestIdleCallback?: (callback: () => void, options?: { timeout?: number }) => number;
      cancelIdleCallback?: (handle: number) => void;
    };
    const warm = () => {
      for (const sessionId of sessionIds) requestPrefetch(sessionId);
    };
    const idle = host.requestIdleCallback?.(warm, { timeout: 800 });
    const timer = idle === undefined ? window.setTimeout(warm, 160) : 0;
    return () => {
      if (idle !== undefined) host.cancelIdleCallback?.(idle);
      if (timer) window.clearTimeout(timer);
    };
  }, [onPrefetchSession, open, requestPrefetch, sessionsReady, likelyRows]);
  return requestPrefetch;
}

/** Sessions in sidebar order: activity-sorted task rows, split into favorites and
 *  the rest, with the user's list-order preferences applied. */
export function useSessionOrdering(
  sessions: readonly DesktopSessionSummary[],
  hasSessionSurface: boolean,
  showAgents: boolean,
  contactHomeIds: ReadonlySet<string> | null
) {
  const projectionRef = useRef<SessionOrderingProjection | undefined>(undefined);
  const projection = useMemo(() => {
    const next = projectSessionOrdering(sessions, hasSessionSurface, showAgents, contactHomeIds, projectionRef.current);
    projectionRef.current = next;
    return next;
  }, [hasSessionSurface, sessions, showAgents, contactHomeIds]);
  const sessionsById = useMemo(() => new Map(sessions.map((session) => [session.id, session])), [sessions]);
  const allRows = useMemo(() => rowsOfIds(projection.allIds, sessionsById), [projection.allIds, sessionsById]);
  const [orderPrefs, setOrderPrefs] = useState(readOrderPrefs);
  const [customOrders, setCustomOrders] = useState(readCustomOrders);
  const activityFavoriteRows = useMemo(
    () => rowsOfIds(projection.favoriteIds, sessionsById),
    [projection.favoriteIds, sessionsById]
  );
  const favoriteRows = useMemo(
    () => applySessionOrder(activityFavoriteRows, orderPrefs.favorites, customOrders.favorites),
    [activityFavoriteRows, orderPrefs.favorites, customOrders.favorites]
  );
  // Every unarchived session: what is not shown by 즐겨찾기 or a status group
  // (each may be hidden) rests in 최근 or its folder.
  const liveRows = useMemo(() => allRows.filter((session) => !session.archived), [allRows]);
  const rows = useMemo(
    () => applySessionOrder(liveRows, orderPrefs.sessions, customOrders.recent),
    [liveRows, orderPrefs.sessions, customOrders.recent]
  );
  const updateOrderPrefs = useCallback((update: Partial<SessionOrderPrefs>) => {
    setOrderPrefs((current) => {
      const next = { ...current, ...update };
      writeOrderPrefs(next);
      return next;
    });
  }, []);
  const updateCustomOrders = useCallback((update: (current: CustomSessionOrders) => CustomSessionOrders) => {
    setCustomOrders((current) => {
      const next = update(current);
      if (next !== current) writeCustomOrders(next);
      return next;
    });
  }, []);
  return {
    allRows,
    orderPrefs,
    customOrders,
    activityFavoriteRows,
    favoriteRows,
    liveRows,
    rows,
    updateOrderPrefs,
    updateCustomOrders,
  };
}

/** Opens and scrolls to the folder of a newly added project. */
function useProjectReveal(
  activityProjectGroups: readonly ProjectSessionGroup[],
  revealedProject: { path: string; nonce: number } | undefined,
  updateProjectOpen: (update: (current: OpenMap) => OpenMap) => void
) {
  const revealedNonceRef = useRef(revealedProject?.nonce ?? 0);
  useEffect(() => {
    if (!revealedProject || revealedNonceRef.current === revealedProject.nonce) return;
    const key = projectIdentity(revealedProject.path);
    if (!activityProjectGroups.some((group) => group.key === key)) return;
    revealedNonceRef.current = revealedProject.nonce;
    updateProjectOpen((current) => withOpen(current, key, true));
    window.requestAnimationFrame(() =>
      document.querySelector(`[data-project-key="${CSS.escape(key)}"]`)?.scrollIntoView({ block: 'nearest' })
    );
  }, [activityProjectGroups, revealedProject, updateProjectOpen]);
}

/** Registered projects as sidebar folders over the session rows: grouping and
 *  the user's folder order. A folder shows the project's sessions no placing
 *  group (즐겨찾기, a status group) shows. */
export function useProjectGroups({
  allRows,
  projects,
  revealedProject,
  orderPrefs,
  customOrders,
  updateProjectOpen,
  statusPlacement,
}: {
  allRows: readonly DesktopSessionSummary[];
  projects: readonly DesktopProjectSummary[];
  revealedProject: { path: string; nonce: number } | undefined;
  orderPrefs: SessionOrderPrefs;
  customOrders: CustomSessionOrders;
  updateProjectOpen: (update: (current: OpenMap) => OpenMap) => void;
  statusPlacement: SidebarStatusPlacement;
}) {
  // Membership holds every unarchived session of the project (drops, menus,
  // the custom order); the folder shows only the ones resting there.
  const activityProjectGroups = useMemo(
    () =>
      projects.length === 0
        ? []
        : groupProjectSessions(
            projects,
            allRows.filter((session) => !session.archived)
          ),
    [allRows, projects]
  );
  const activityProjectKeys = useMemo(() => activityProjectGroups.map((group) => group.key), [activityProjectGroups]);
  const projectOrder = useSharedSidebarOrder(
    SIDEBAR_PROJECT_PREFIX,
    'easyhub:session-sidebar-project-order',
    activityProjectKeys,
    { dropAnchor: ':scope > .project-folder' }
  );
  const projectOrders = useMemo(() => {
    const orders = new Map<string, DesktopSessionSummary[]>();
    for (const group of activityProjectGroups) {
      orders.set(group.key, applySessionOrder(group.rows, orderPrefs.sessions, customOrders[`project:${group.key}`]));
    }
    return orders;
  }, [activityProjectGroups, customOrders, orderPrefs.sessions]);
  const projectGroups = useMemo(() => {
    const byKey = new Map(activityProjectGroups.map((group) => [group.key, group]));
    return projectOrder.orderedIds.flatMap((key) => {
      const group = byKey.get(key);
      if (!group) return [];
      const rows = restingRows(projectOrders.get(key) ?? group.rows, statusPlacement);
      return [{ ...group, rows, shownElsewhere: group.rows.length - rows.length }];
    });
  }, [activityProjectGroups, projectOrders, projectOrder.orderedIds, statusPlacement]);
  useProjectReveal(activityProjectGroups, revealedProject, updateProjectOpen);
  return { activityProjectGroups, projectOrder, projectGroups, projectOrders };
}

/** Keeps the selected session's row in view of the list: each time it comes
 *  to rest (selected, or moved there by its status), its resting place opens:
 *  최근, or its project folder (and branch) with enough rows shown to reach
 *  it. Once per arrival, so folding it again while the session stays there
 *  sticks. A status group, like 즐겨찾기 and 보관됨, keeps the user's fold:
 *  its folded heading carries the session's mark. */
export function useSelectedSessionReveal({
  selectedId,
  statusPlacement,
  recentRows,
  projectGroups,
  openSection,
  updateProjectOpen,
  revealProjectRows,
}: {
  selectedId: string;
  statusPlacement: SidebarStatusPlacement;
  recentRows: readonly DesktopSessionSummary[];
  projectGroups: readonly ProjectSessionGroup[];
  openSection(section: string): void;
  updateProjectOpen: (update: (current: OpenMap) => OpenMap) => void;
  revealProjectRows(key: string, rows: number): void;
}) {
  const revealedRef = useRef('');
  useEffect(() => {
    if (!selectedId) {
      revealedRef.current = '';
      return;
    }
    const holds = (rows: readonly DesktopSessionSummary[]) => rows.some((session) => session.id === selectedId);
    let status = '';
    if (statusPlacement.needs.includes(selectedId)) status = 'needs';
    else if (statusPlacement.working.includes(selectedId)) status = 'working';
    const section = status || (holds(recentRows) ? 'recent' : '');
    const group = section ? undefined : projectGroups.find((candidate) => holds(candidate.rows));
    const home = section || (group ? `project:${group.key}` : '');
    // Not listed yet (the catalog lands after the selection): wait for it.
    if (!home || revealedRef.current === `${selectedId}\n${home}`) return;
    revealedRef.current = `${selectedId}\n${home}`;
    if (status) return;
    if (!group) {
      openSection('recent');
      return;
    }
    // In a project split by branch, the session's branch sub-category opens
    // and shows all its rows; else the folder shows the fork groups up to it.
    const branch = splitBranchRows(group.rows).branches.find((candidate) => holds(candidate.rows));
    updateProjectOpen((current) => {
      const opened = withOpen(current, group.key, true);
      return branch ? withOpen(opened, projectBranchKey(group.key, branch.name), true) : opened;
    });
    if (branch) return;
    let covered = 0;
    for (const fork of groupForkRows(group.rows)) {
      covered += 1 + fork.forks.length;
      if (fork.session.id === selectedId || holds(fork.forks)) break;
    }
    revealProjectRows(group.key, covered);
  }, [selectedId, statusPlacement, recentRows, projectGroups, openSection, updateProjectOpen, revealProjectRows]);
}
