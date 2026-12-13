import type React from 'react';
import { useCallback, useMemo, useRef, useState } from 'react';

import type { DesktopSessionSummary } from '../../shared/contract';
import type { ProjectSessionGroup, SectionSessionDrop, SessionGapDrop } from '../session-sidebar-sections';
import { type OpenMap, withOpen } from '../sidebar-open-state';

/** Drop keys of the Favorites and Recent sections; project keys are paths, so no clash. */
const FAVORITES_DROP_KEY = ':favorites';
const RECENT_DROP_KEY = ':recent';

const NO_DRAG = { id: '', from: '' };

/** Gap between open sections (10-rail-pages.css `.sidebar-recent + .sidebar-recent`). */
const DROP_ZONE_REACH = 20;

/** Key of the drop target nearest the pointer, within the section gap. */
function nearestDropZone(event: React.DragEvent<HTMLElement>): string {
  let best = '';
  let bestDistance = Number.POSITIVE_INFINITY;
  for (const zone of event.currentTarget.querySelectorAll<HTMLElement>('[data-session-drop-zone]')) {
    const { top, bottom } = zone.getBoundingClientRect();
    const distance = Math.max(top - event.clientY, event.clientY - bottom, 0);
    if (distance <= DROP_ZONE_REACH && distance < bestDistance) {
      best = zone.dataset.sessionDropZone ?? '';
      bestDistance = distance;
    }
  }
  return best;
}

/** Dragging a session row onto a project folder moves it there; onto
 *  Favorites, it stars it; onto Recent, it leaves the grouping it came from. */
export function useSessionFolderDrop(
  activityProjectGroups: readonly ProjectSessionGroup[],
  onMoveSessionToProject: ((sessionId: string, projectPath: string) => Promise<void>) | undefined,
  updateProjectOpen: (update: (current: OpenMap) => OpenMap) => void,
  allRows: readonly DesktopSessionSummary[],
  onFavoriteSession: (sessionId: string, favorite: boolean) => Promise<void>
) {
  // Dragging a session row over a project folder moves it there. Only the
  // folder the session is not already in is a valid target; anything else
  // gets no highlight and no drop.
  const sessionGroupKeys = useMemo(() => {
    const keys = new Map<string, string>();
    for (const group of activityProjectGroups) for (const session of group.rows) keys.set(session.id, group.key);
    return keys;
  }, [activityProjectGroups]);
  // The dragged session and the list its drag started in (the row's list
  // key: 'favorites', 'recent' or 'project:<key>').
  const [dragged, setDragged] = useState(NO_DRAG);
  const draggedSessionId = dragged.id;
  const setDraggedSession = useCallback((id: string, from = '') => setDragged(id ? { id, from } : NO_DRAG), []);
  const [sessionDropKey, setSessionDropKey] = useState('');
  // The native event a drop target already took, so the scroller above it
  // neither re-handles nor clears it.
  const claimedEvent = useRef<Event | null>(null);
  const moveSession = (sessionId: string, projectPath: string) => {
    void onMoveSessionToProject?.(sessionId, projectPath).catch(() => {});
  };
  const canDropSession = (group: ProjectSessionGroup) =>
    Boolean(onMoveSessionToProject && draggedSessionId) && sessionGroupKeys.get(draggedSessionId) !== group.key;
  const sessionDrop = onMoveSessionToProject && {
    activeKey: sessionDropKey,
    dragging: Boolean(draggedSessionId),
    onDragOver: (group: ProjectSessionGroup, event: React.DragEvent<HTMLElement>) => {
      if (!canDropSession(group)) {
        setSessionDropKey('');
        return false;
      }
      event.preventDefault();
      claimedEvent.current = event.nativeEvent;
      event.dataTransfer.dropEffect = 'move';
      setSessionDropKey(group.key);
      return true;
    },
    onDragLeave: (group: ProjectSessionGroup, event: React.DragEvent<HTMLElement>) => {
      if (event.currentTarget.contains(event.relatedTarget as Node | null)) return;
      setSessionDropKey((current) => (current === group.key ? '' : current));
    },
    onDrop: (group: ProjectSessionGroup, event: React.DragEvent<HTMLElement>) => {
      if (!canDropSession(group)) return false;
      event.preventDefault();
      claimedEvent.current = event.nativeEvent;
      const sessionId = draggedSessionId;
      setSessionDropKey('');
      setDragged(NO_DRAG);
      updateProjectOpen((current) => withOpen(current, group.key, true));
      moveSession(sessionId, group.path);
      return true;
    },
  };
  // Favorites takes a dragged session that is not starred yet (and not
  // archived: Favorites hides archived rows); a favorite's own drag keeps
  // reordering the list.
  const favoriteCandidateIds = useMemo(
    () => new Set(allRows.filter((session) => !session.favorite && !session.archived).map((session) => session.id)),
    [allRows]
  );
  // Favorites and Recent: one target spanning the whole section.
  const sectionDrop = (key: string, available: boolean, drop: (sessionId: string) => void): SectionSessionDrop => ({
    key,
    available,
    active: sessionDropKey === key,
    onDragOver: (event) => {
      if (!available) return false;
      event.preventDefault();
      claimedEvent.current = event.nativeEvent;
      event.dataTransfer.dropEffect = 'move';
      setSessionDropKey(key);
      return true;
    },
    onDragLeave: (event) => {
      if (event.currentTarget.contains(event.relatedTarget as Node | null)) return;
      setSessionDropKey((current) => (current === key ? '' : current));
    },
    onDrop: (event) => {
      if (!available) return false;
      event.preventDefault();
      claimedEvent.current = event.nativeEvent;
      const sessionId = draggedSessionId;
      setSessionDropKey('');
      setDragged(NO_DRAG);
      drop(sessionId);
      return true;
    },
  });
  const favoriteDrop = sectionDrop(
    FAVORITES_DROP_KEY,
    Boolean(draggedSessionId) && favoriteCandidateIds.has(draggedSessionId),
    (sessionId) => void onFavoriteSession(sessionId, true).catch(() => {})
  );
  // Recent takes a session back out of the grouping its drag started in: out
  // of Favorites it is unstarred, out of a project folder it leaves the
  // project (the menu's Remove from project). Recent's own rows keep
  // reordering the list.
  const fromFavorites = dragged.from === 'favorites';
  const fromProject = Boolean(onMoveSessionToProject) && dragged.from.startsWith('project:');
  const recentDrop = sectionDrop(RECENT_DROP_KEY, fromFavorites || fromProject, (sessionId) => {
    if (fromFavorites) void onFavoriteSession(sessionId, false).catch(() => {});
    else moveSession(sessionId, '');
  });
  const sectionDrops = [favoriteDrop, recentDrop];
  const gapTarget = (event: React.DragEvent<HTMLElement>) => {
    const zone = event.target === event.currentTarget ? nearestDropZone(event) : '';
    return {
      section: sectionDrops.find((entry) => entry.key === zone),
      group: activityProjectGroups.find((entry) => entry.key === zone),
    };
  };
  const gapDrop: SessionGapDrop = {
    onDragOver: (event) => {
      if (claimedEvent.current === event.nativeEvent) return;
      const { section, group } = gapTarget(event);
      const taken = section ? section.onDragOver(event) : group && sessionDrop?.onDragOver(group, event);
      if (!taken) setSessionDropKey('');
    },
    // Leaving the sidebar (or the window) mid-drag ends no drop, so the
    // outline of the last gap hit would stay on.
    onDragLeave: (event) => {
      if (event.currentTarget.contains(event.relatedTarget as Node | null)) return;
      setSessionDropKey('');
    },
    onDrop: (event) => {
      if (claimedEvent.current === event.nativeEvent) return;
      const { section, group } = gapTarget(event);
      if (section) section.onDrop(event);
      else if (group) sessionDrop?.onDrop(group, event);
      setSessionDropKey('');
    },
  };
  return {
    sessionGroupKeys,
    moveSession,
    sessionDrop,
    favoriteDrop,
    recentDrop,
    gapDrop,
    setDraggedSession,
    setSessionDropKey,
  };
}
