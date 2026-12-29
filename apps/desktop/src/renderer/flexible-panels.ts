// Flexible Panels layout manager:
// - Stack, reorder, and drag side views (Files, Usage, Terminal, Changes, Diffs)
//   across left dock, right side panel, and split panes
// - Preserve per-view scroll and draft state across zone moves
// - Separate Changes file list from individual file diffs
// - Persist bottom-docked panel height cleanly across sessions
import { safeLocalStorage } from './local-storage';

export type FlexibleViewId = 'files' | 'usage' | 'terminal' | 'changes' | 'diffs';
export type FlexibleZoneId = 'left-dock' | 'right-panel' | 'split-pane';

export const FLEXIBLE_VIEW_IDS: readonly FlexibleViewId[] = ['files', 'usage', 'terminal', 'changes', 'diffs'];
export const FLEXIBLE_ZONE_IDS: readonly FlexibleZoneId[] = ['left-dock', 'right-panel', 'split-pane'];

export interface FlexibleViewPreservedState {
  scrollTop: number;
  draft: string;
}

export interface IndividualDiffTab {
  id: string;
  path: string;
  source: 'staged' | 'unstaged' | 'commit' | 'session';
}

export interface FlexiblePanelsLayout {
  zones: Record<FlexibleZoneId, FlexibleViewId[][]>;
  bottomDockHeight: number;
  /** Individual diff tabs kept distinct from the Changes file list. */
  openDiffs: IndividualDiffTab[];
  activeDiffId: string | null;
}

export const FLEXIBLE_PANELS_STORAGE_KEY = 'easyhub.desktop.flexible-panels.v1';
export const BOTTOM_DOCK_MIN_HEIGHT = 160;
export const BOTTOM_DOCK_MAX_HEIGHT = 720;
export const BOTTOM_DOCK_DEFAULT_HEIGHT = 300;
const CHANGE_EVENT = 'easyhub:flexible-panels-changed';

const VIEW_SET = new Set<string>(FLEXIBLE_VIEW_IDS);

export const DEFAULT_FLEXIBLE_PANELS_LAYOUT: FlexiblePanelsLayout = {
  zones: {
    'left-dock': [['files'], ['usage']],
    'right-panel': [['changes'], ['diffs'], ['terminal']],
    'split-pane': [],
  },
  bottomDockHeight: BOTTOM_DOCK_DEFAULT_HEIGHT,
  openDiffs: [],
  activeDiffId: null,
};

export function clampBottomDockHeight(height: number): number {
  if (!Number.isFinite(height)) return BOTTOM_DOCK_DEFAULT_HEIGHT;
  return Math.max(BOTTOM_DOCK_MIN_HEIGHT, Math.min(BOTTOM_DOCK_MAX_HEIGHT, Math.round(height)));
}

function cloneZones(zones: Record<FlexibleZoneId, FlexibleViewId[][]>): Record<FlexibleZoneId, FlexibleViewId[][]> {
  return {
    'left-dock': zones['left-dock'].map((stack) => [...stack]),
    'right-panel': zones['right-panel'].map((stack) => [...stack]),
    'split-pane': zones['split-pane'].map((stack) => [...stack]),
  };
}

export function normalizeFlexiblePanelsLayout(raw: unknown): FlexiblePanelsLayout {
  const input = raw && typeof raw === 'object' ? (raw as Partial<FlexiblePanelsLayout>) : {};
  const rawZones = input.zones && typeof input.zones === 'object' ? input.zones : ({} as Record<string, unknown>);
  const seen = new Set<FlexibleViewId>();
  const zones: Record<FlexibleZoneId, FlexibleViewId[][]> = {
    'left-dock': [],
    'right-panel': [],
    'split-pane': [],
  };
  for (const zone of FLEXIBLE_ZONE_IDS) {
    const stacks = Array.isArray(rawZones[zone]) ? rawZones[zone] : [];
    for (const rawStack of stacks) {
      if (!Array.isArray(rawStack)) continue;
      const stack: FlexibleViewId[] = [];
      for (const item of rawStack) {
        if (typeof item === 'string' && VIEW_SET.has(item)) {
          const id = item as FlexibleViewId;
          if (!seen.has(id)) {
            seen.add(id);
            stack.push(id);
          }
        }
      }
      if (stack.length > 0) zones[zone].push(stack);
    }
  }
  // Ensure every default view is seated if missing from persisted storage.
  for (const zone of FLEXIBLE_ZONE_IDS) {
    for (const defaultStack of DEFAULT_FLEXIBLE_PANELS_LAYOUT.zones[zone]) {
      for (const id of defaultStack) {
        if (!seen.has(id)) {
          seen.add(id);
          zones[zone].push([id]);
        }
      }
    }
  }
  const openDiffs = Array.isArray(input.openDiffs)
    ? input.openDiffs.filter(
        (entry): entry is IndividualDiffTab =>
          Boolean(entry) && typeof entry === 'object' && typeof entry.id === 'string' && typeof entry.path === 'string'
      )
    : [];
  const activeDiffId =
    typeof input.activeDiffId === 'string' && openDiffs.some((entry) => entry.id === input.activeDiffId)
      ? input.activeDiffId
      : (openDiffs[0]?.id ?? null);
  return {
    zones,
    bottomDockHeight: clampBottomDockHeight(Number(input.bottomDockHeight ?? BOTTOM_DOCK_DEFAULT_HEIGHT)),
    openDiffs,
    activeDiffId,
  };
}

/** Moves `viewId` into `targetZone` either as its own slot or stacked onto `targetViewId`. */
export function moveFlexibleView(
  layout: FlexiblePanelsLayout,
  viewId: FlexibleViewId,
  targetZone: FlexibleZoneId,
  options: {
    targetViewId?: FlexibleViewId | null;
    placement?: 'before' | 'after' | 'stack';
  } = {}
): FlexiblePanelsLayout {
  const { targetViewId = null, placement = 'after' } = options;
  if (targetViewId === viewId) return layout;
  const zones = cloneZones(layout.zones);
  for (const zone of FLEXIBLE_ZONE_IDS) {
    zones[zone] = zones[zone]
      .map((stack) => stack.filter((entry) => entry !== viewId))
      .filter((stack) => stack.length > 0);
  }
  const targetStacks = zones[targetZone];
  const targetIndex = targetViewId ? targetStacks.findIndex((stack) => stack.includes(targetViewId)) : -1;
  if (targetIndex < 0) {
    targetStacks.push([viewId]);
  } else if (placement === 'stack') {
    targetStacks[targetIndex].push(viewId);
  } else {
    targetStacks.splice(placement === 'after' ? targetIndex + 1 : targetIndex, 0, [viewId]);
  }
  return { ...layout, zones };
}

/** Reorders a view within its current stack or across stacks in the same zone. */
export function reorderFlexibleViewInZone(
  layout: FlexiblePanelsLayout,
  zone: FlexibleZoneId,
  sourceId: FlexibleViewId,
  targetId: FlexibleViewId,
  placement: 'before' | 'after' = 'before'
): FlexiblePanelsLayout {
  return moveFlexibleView(layout, sourceId, zone, { targetViewId: targetId, placement });
}

/** Opens an individual file diff in the Diffs view without replacing the Changes file list. */
export function openIndividualDiffTab(layout: FlexiblePanelsLayout, tab: IndividualDiffTab): FlexiblePanelsLayout {
  const exists = layout.openDiffs.some((entry) => entry.id === tab.id);
  const openDiffs = exists ? layout.openDiffs : [...layout.openDiffs, tab];
  return { ...layout, openDiffs, activeDiffId: tab.id };
}

export function closeIndividualDiffTab(layout: FlexiblePanelsLayout, diffId: string): FlexiblePanelsLayout {
  const openDiffs = layout.openDiffs.filter((entry) => entry.id !== diffId);
  const activeDiffId =
    layout.activeDiffId === diffId ? (openDiffs[openDiffs.length - 1]?.id ?? null) : layout.activeDiffId;
  return { ...layout, openDiffs, activeDiffId };
}

export function resizeBottomDockHeight(layout: FlexiblePanelsLayout, nextHeight: number): FlexiblePanelsLayout {
  return { ...layout, bottomDockHeight: clampBottomDockHeight(nextHeight) };
}

// Per-view scroll & draft preservation across dock/panel/split transfers.
const preservedStates = new Map<FlexibleViewId, FlexibleViewPreservedState>();

export function preserveFlexibleViewState(
  viewId: FlexibleViewId,
  patch: Partial<FlexibleViewPreservedState>
): FlexibleViewPreservedState {
  const prev = preservedStates.get(viewId) ?? { scrollTop: 0, draft: '' };
  const next: FlexibleViewPreservedState = {
    scrollTop:
      typeof patch.scrollTop === 'number' && Number.isFinite(patch.scrollTop)
        ? Math.max(0, patch.scrollTop)
        : prev.scrollTop,
    draft: typeof patch.draft === 'string' ? patch.draft : prev.draft,
  };
  preservedStates.set(viewId, next);
  return next;
}

export function getPreservedFlexibleViewState(viewId: FlexibleViewId): FlexibleViewPreservedState {
  return preservedStates.get(viewId) ?? { scrollTop: 0, draft: '' };
}

export function clearPreservedFlexibleViewStates(): void {
  preservedStates.clear();
}

export function getFlexiblePanelsLayout(): FlexiblePanelsLayout {
  try {
    const raw = safeLocalStorage()?.getItem(FLEXIBLE_PANELS_STORAGE_KEY);
    return raw ? normalizeFlexiblePanelsLayout(JSON.parse(raw)) : DEFAULT_FLEXIBLE_PANELS_LAYOUT;
  } catch {
    return DEFAULT_FLEXIBLE_PANELS_LAYOUT;
  }
}

export function saveFlexiblePanelsLayout(layout: FlexiblePanelsLayout): FlexiblePanelsLayout {
  const normalized = normalizeFlexiblePanelsLayout(layout);
  safeLocalStorage()?.setItem(FLEXIBLE_PANELS_STORAGE_KEY, JSON.stringify(normalized));
  if (typeof window !== 'undefined') {
    window.dispatchEvent(new window.Event(CHANGE_EVENT));
  }
  return normalized;
}

export function resetFlexiblePanelsLayout(): FlexiblePanelsLayout {
  return saveFlexiblePanelsLayout(DEFAULT_FLEXIBLE_PANELS_LAYOUT);
}

export function subscribeFlexiblePanelsLayout(listener: () => void): () => void {
  if (typeof window === 'undefined') return () => undefined;
  const onStorage = (event: StorageEvent) => {
    if (event.key === FLEXIBLE_PANELS_STORAGE_KEY) listener();
  };
  window.addEventListener(CHANGE_EVENT, listener);
  window.addEventListener('storage', onStorage);
  return () => {
    window.removeEventListener(CHANGE_EVENT, listener);
    window.removeEventListener('storage', onStorage);
  };
}
