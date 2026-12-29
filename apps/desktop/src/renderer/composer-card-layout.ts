import { useLayoutEffect, useRef, useState, type RefObject } from 'react';

/** Free width the one-line layout needs beyond its items before the card gives
 *  the line back; without it a width on the boundary would flip every resize. */
export const CARD_RETURN_ROOM = 24;
/** Maximum rapid layout flips allowed within OSCILLATION_WINDOW_MS before latching to card layout. */
export const MAX_LAYOUT_TRANSITIONS = 4;
export const OSCILLATION_WINDOW_MS = 250;
// The route label's divider: 1px plus its 2px margins.
const ROUTE_DIVIDER = 5;

/** Whether the card is wanted: it takes over once the one-line layout's items
 *  (`required`, natural widths) outgrow the line, and gives it back once they
 *  fit with CARD_RETURN_ROOM to spare. */
export function wantsCard(required: number, available: number, card: boolean): boolean {
  return required + (card ? CARD_RETURN_ROOM : 0) > available;
}

export interface LayoutOscillationGuard {
  /** Decides the next card-layout boolean while breaking infinite boundary-width oscillation. */
  next(required: number, available: number, currentCard: boolean, now?: number): boolean;
  /** True when the breaker latched into card mode to stop oscillation. */
  isLatched(): boolean;
  /** Clears transition history and any active oscillation latch. */
  reset(): void;
}

/** Guards one-line/card transitions against infinite resize oscillation at boundary widths.
 *  When rapid back-and-forth transitions hit MAX_LAYOUT_TRANSITIONS inside OSCILLATION_WINDOW_MS,
 *  the guard latches to `card = true` until `available` grows meaningfully past the latched width. */
export function createLayoutOscillationGuard({
  maxTransitions = MAX_LAYOUT_TRANSITIONS,
  windowMs = OSCILLATION_WINDOW_MS,
  returnRoom = CARD_RETURN_ROOM,
}: {
  maxTransitions?: number;
  windowMs?: number;
  returnRoom?: number;
} = {}): LayoutOscillationGuard {
  let timestamps: number[] = [];
  let latchedWidth: number | null = null;

  return {
    next(required, available, currentCard, now = performance.now()) {
      if (!Number.isFinite(required) || !Number.isFinite(available) || available <= 0) {
        return currentCard;
      }
      if (latchedWidth !== null) {
        // Stay latched in card layout until the container genuinely grows beyond the hysteresis margin.
        if (available > latchedWidth + returnRoom && !wantsCard(required, available, true)) {
          latchedWidth = null;
          timestamps = [];
          return false;
        }
        return true;
      }
      const desired = wantsCard(required, available, currentCard);
      if (desired === currentCard) return currentCard;
      timestamps = timestamps.filter((at) => now - at <= windowMs);
      timestamps.push(now);
      if (timestamps.length >= maxTransitions) {
        latchedWidth = available;
        return true;
      }
      return desired;
    },
    isLatched() {
      return latchedWidth !== null;
    },
    reset() {
      timestamps = [];
      latchedWidth = null;
    },
  };
}

const width = (element: Element | null | undefined) => element?.getBoundingClientRect().width ?? 0;

/** The model pill and gauge at their natural width, a label an ellipsis cut
 *  counted in full. The route label and its divider are counted apart. */
function modelControlsWidth(controls: Element | null | undefined): number {
  const modelLabel = controls?.querySelector('.model-route-label');
  let total = 0;
  for (const child of Array.from(controls?.children ?? [])) {
    if (!child.matches('.composer-route-label, .composer-route-divider')) total += width(child);
  }
  return total + Math.max(0, (modelLabel?.scrollWidth ?? 0) - (modelLabel?.clientWidth ?? 0));
}

function oneLineItemsWidth(form: HTMLElement, line: HTMLElement): number {
  const readout = line.querySelector<HTMLElement>(':scope > .composer-usage-readout');
  const pickers = line.querySelector(':scope > .composer-model-line-context');
  const label = line.querySelector('.composer-route-label');
  const controls =
    form.querySelector('.composer-model-line-controls') ?? line.querySelector('.composer-model-line-controls');
  return (
    Number(readout?.dataset.fullWidth ?? 0) +
    (pickers?.scrollWidth ?? 0) +
    (label ? width(label) + ROUTE_DIVIDER : 0) +
    modelControlsWidth(controls)
  );
}

// The line's side padding (`.composer-model-line`), for the card of the "simple"
// style, which has no line under it to measure: the form is as wide as it would be.
const LINE_PADDING = 16;

/** Whether a PC composer's one-line layout cannot show every item in full, so
 *  the card (Composer.tsx) is the layout. Measured from the items' natural
 *  widths in either layout, with hysteresis and an oscillation breaker so a
 *  boundary width can never loop infinitely. */
export function useOneLineOverflow(form: RefObject<HTMLElement | null>, active: boolean, layoutKey?: unknown): boolean {
  const [overflow, setOverflow] = useState(false);
  const guardRef = useRef<LayoutOscillationGuard | null>(null);
  if (!guardRef.current) guardRef.current = createLayoutOscillationGuard();

  // biome-ignore lint/correctness/useExhaustiveDependencies: layoutKey intentionally resets and re-measures on handoff/reveal; overflow is deliberately excluded to prevent synchronous tear-down/re-observe oscillation loops
  useLayoutEffect(() => {
    const guard = guardRef.current;
    if (!guard) return;
    guard.reset();
    if (!active) {
      setOverflow(false);
      return undefined;
    }
    const element = form.current;
    if (!element) return undefined;
    const lineOf = () => {
      const next = element.nextElementSibling as HTMLElement | null;
      return next?.matches('.composer-model-line') ? next : null;
    };
    const footer = element.querySelector('.composer-footer');
    const mutationOptions: MutationObserverInit = {
      childList: true,
      subtree: true,
      characterData: true,
      attributes: true,
      attributeFilter: ['data-full-width'],
    };
    let observedLine: HTMLElement | null = null;
    const measure = () => {
      const line = lineOf();
      const boxWidth = line ? line.clientWidth : element.clientWidth;
      // Hidden surfaces (display: none / hidden ancestor) report 0px; wait for reveal.
      if (boxWidth <= 0) return;
      let available = element.clientWidth - LINE_PADDING;
      if (line) {
        const style = window.getComputedStyle(line);
        available = line.clientWidth - Number.parseFloat(style.paddingLeft) - Number.parseFloat(style.paddingRight);
      }
      const required = oneLineItemsWidth(element, line ?? element);
      setOverflow((card) => guard.next(required, available, card));
    };
    // The form exists in every layout and is as wide as the line, so a line
    // that comes or goes never orphans the resize observation.
    const resize = new ResizeObserver(measure);
    resize.observe(element);
    // The model, effort, workflow or readout figures change a width without
    // resizing the line; the controls also move between the card's row and the line.
    const mutation = new MutationObserver(measure);
    if (footer) mutation.observe(footer, mutationOptions);
    const bindLine = () => {
      const line = lineOf();
      if (line === observedLine) return;
      if (observedLine && typeof resize.unobserve === 'function') resize.unobserve(observedLine);
      observedLine = line;
      mutation.disconnect();
      if (footer) mutation.observe(footer, mutationOptions);
      if (line) {
        resize.observe(line);
        mutation.observe(line, mutationOptions);
      }
    };
    bindLine();
    measure();
    const parent = element.parentElement;
    const siblings = parent
      ? new MutationObserver(() => {
          bindLine();
          measure();
        })
      : null;
    if (siblings && parent) siblings.observe(parent, { childList: true });
    document.fonts?.addEventListener('loadingdone', measure);
    return () => {
      resize.disconnect();
      mutation.disconnect();
      siblings?.disconnect();
      document.fonts?.removeEventListener('loadingdone', measure);
    };
  }, [form, active, layoutKey]);
  return active && overflow;
}
