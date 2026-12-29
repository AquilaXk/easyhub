import type React from 'react';
import { useCallback, useEffect, useLayoutEffect, useRef, useState } from 'react';

import type { TranscriptItem } from '../desktop-types';

const TOOL_DISCLOSURE_LIMIT = 1_000;
const toolDisclosureStates = new Map<string, boolean>();

export function toolDisclosureKey(item: TranscriptItem, scope: string): string {
  const id = String(item.id ?? '').trim();
  return id ? `${scope}:${id}` : '';
}

function rememberToolDisclosure(key: string, open: boolean): void {
  if (!key) return;
  toolDisclosureStates.delete(key);
  toolDisclosureStates.set(key, open);
  while (toolDisclosureStates.size > TOOL_DISCLOSURE_LIMIT) {
    const oldest = toolDisclosureStates.keys().next().value;
    if (typeof oldest !== 'string') break;
    toolDisclosureStates.delete(oldest);
  }
}

// Disclosure state is visit-scoped and survives virtualized row remounts.
export function resetToolDisclosureScope(scope: string): void {
  if (!scope) return;
  const prefix = `${scope}:`;
  for (const key of [...toolDisclosureStates.keys()]) {
    if (key.startsWith(prefix)) toolDisclosureStates.delete(key);
  }
}

// The expansion view is part of the key: switching it starts from its own
// defaults, and switching back to a saved mode finds the rows as they were left.
export function toolActivityDisclosureKey(items: readonly TranscriptItem[], scope: string, viewKey: string): string {
  const id = String(items[0]?.id ?? '').trim();
  return id ? `${scope}:${viewKey}:tool-activity:${id}` : '';
}

/** Open state remembered per disclosure key across virtualized remounts. The
 *  transcript row's ResizeObserver picks up the height a flip changes.
 *  `chosen` is false while the row only follows `defaultOpen`. */
export function useRememberedDisclosure(
  disclosureKey: string,
  defaultOpen = false
): [open: boolean, toggle: () => void, chosen: boolean, keepOpen: () => void] {
  const read = () => (disclosureKey ? toolDisclosureStates.get(disclosureKey) : undefined);
  const [remembered, setRemembered] = useState(read);
  // biome-ignore lint/correctness/useExhaustiveDependencies: read is a fresh closure over disclosureKey.
  useLayoutEffect(() => {
    setRemembered(read());
  }, [disclosureKey]);
  const open = remembered ?? defaultOpen;
  const choose = (next: boolean) => {
    rememberToolDisclosure(disclosureKey, next);
    setRemembered(next);
  };
  return [open, () => choose(!open), remembered !== undefined, () => choose(true)];
}

export interface AnchorViewportSnapshot {
  readonly element: HTMLElement;
  readonly scroller: HTMLElement;
  readonly topBefore: number;
}

/** Captures a clicked disclosure header's viewport Y position inside the owning
 *  `.transcript` scroller before expand/collapse mutates layout height. */
export function captureAnchorViewportY(element: HTMLElement | null): AnchorViewportSnapshot | null {
  if (!element || typeof element.getBoundingClientRect !== 'function') return null;
  const scroller = element.closest<HTMLElement>('.transcript');
  if (!scroller) return null;
  const topBefore = element.getBoundingClientRect().top;
  if (!Number.isFinite(topBefore)) return null;
  return { element, scroller, topBefore };
}

/** Restores the clicked disclosure header to its exact pre-toggle viewport Y
 *  coordinate (zero visual jump) by shifting `scroller.scrollTop` by the delta. */
export function restoreAnchorViewportY(snapshot: AnchorViewportSnapshot | null): number {
  if (!snapshot?.element.isConnected || !snapshot.scroller.isConnected) return 0;
  const topAfter = snapshot.element.getBoundingClientRect().top;
  if (!Number.isFinite(topAfter)) return 0;
  const delta = topAfter - snapshot.topBefore;
  if (Math.abs(delta) < 0.5) return 0;
  const maxScroll = Math.max(0, snapshot.scroller.scrollHeight - snapshot.scroller.clientHeight);
  const nextTop = Math.max(0, Math.min(maxScroll, snapshot.scroller.scrollTop + delta));
  const applied = nextTop - snapshot.scroller.scrollTop;
  if (Math.abs(applied) >= 0.5) {
    snapshot.scroller.scrollTop = nextTop;
  }
  return applied;
}

const TOOL_DISCLOSURE_FALLBACK_MS = 260;

function prefersReducedMotion(): boolean {
  return Boolean(window.matchMedia?.('(prefers-reduced-motion: reduce)').matches);
}

/** Disclosure in two steps so user-toggled bodies can animate: it mounts at 0fr
 *  before expanding on a committed frame and unmounts on grid-template-rows
 *  transitionend (with a timer fallback when transitions do not fire). Automatic
 *  transitions (incoming live calls) snap immediately without the 2-rAF delay. */
export function useToolActivityDisclosure(
  panelOpen: boolean,
  shouldAnimateRef?: React.MutableRefObject<boolean>
): {
  rendered: boolean;
  expanded: boolean;
  animating: boolean;
  onTransitionEnd: (event: React.TransitionEvent<HTMLElement>) => void;
} {
  const [rendered, setRendered] = useState(panelOpen);
  const [expanded, setExpanded] = useState(panelOpen);
  const [animating, setAnimating] = useState(false);
  const previousOpenRef = useRef(panelOpen);
  const panelOpenRef = useRef(panelOpen);
  panelOpenRef.current = panelOpen;
  const expandedRef = useRef(expanded);
  expandedRef.current = expanded;
  const animateGateRef = useRef(shouldAnimateRef);
  animateGateRef.current = shouldAnimateRef;
  const fallbackTimerRef = useRef<number | null>(null);

  const clearFallbackTimer = useCallback(() => {
    if (fallbackTimerRef.current !== null) {
      window.clearTimeout(fallbackTimerRef.current);
      fallbackTimerRef.current = null;
    }
  }, []);

  useLayoutEffect(() => {
    if (previousOpenRef.current === panelOpen) return undefined;
    previousOpenRef.current = panelOpen;
    clearFallbackTimer();
    const gate = animateGateRef.current;
    const animate = gate ? gate.current : true;
    if (gate) gate.current = false;

    if (prefersReducedMotion() || !animate) {
      setRendered(panelOpen);
      setExpanded(panelOpen);
      setAnimating(false);
      return undefined;
    }

    if (panelOpen) {
      setRendered(true);
      setAnimating(true);
      const startExpand = () => {
        setAnimating(true);
        setExpanded(true);
        fallbackTimerRef.current = window.setTimeout(() => {
          fallbackTimerRef.current = null;
          setAnimating(false);
        }, TOOL_DISCLOSURE_FALLBACK_MS);
      };
      // No frame clock (a headless DOM): expand on the next task instead.
      if (typeof window.requestAnimationFrame !== 'function') {
        const timer = window.setTimeout(startExpand, 0);
        return () => {
          window.clearTimeout(timer);
          clearFallbackTimer();
        };
      }
      let secondFrame = 0;
      const firstFrame = window.requestAnimationFrame(() => {
        secondFrame = window.requestAnimationFrame(startExpand);
      });
      return () => {
        window.cancelAnimationFrame(firstFrame);
        if (secondFrame) window.cancelAnimationFrame(secondFrame);
        clearFallbackTimer();
      };
    }

    if (!expandedRef.current) {
      setRendered(false);
      setAnimating(false);
      return undefined;
    }

    setAnimating(true);
    setExpanded(false);
    fallbackTimerRef.current = window.setTimeout(() => {
      fallbackTimerRef.current = null;
      setRendered(false);
      setAnimating(false);
    }, TOOL_DISCLOSURE_FALLBACK_MS);
    return () => {
      clearFallbackTimer();
    };
  }, [panelOpen, clearFallbackTimer]);

  useEffect(() => clearFallbackTimer, [clearFallbackTimer]);

  const onTransitionEnd = useCallback(
    (event: React.TransitionEvent<HTMLElement>) => {
      if (event.target !== event.currentTarget) return;
      if (event.propertyName !== 'grid-template-rows') return;
      if (expandedRef.current !== panelOpenRef.current) return;
      clearFallbackTimer();
      setAnimating(false);
      if (!panelOpenRef.current) {
        setRendered(false);
      }
    },
    [clearFallbackTimer]
  );

  return { rendered, expanded, animating, onTransitionEnd };
}
