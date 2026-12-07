/**
 * Pure backlog-proportional paced reveal state and scheduler for agent streams.
 *
 * Design invariants:
 * - Store raw text (`sourceText`) is preserved verbatim and never mutated.
 * - Exposed text is a strict prefix slice (`sourceText.slice(0, revealedChars)`).
 * - First display of a message renders its initial text in full without pacing.
 * - Subsequent streaming deltas advance proportionally to backlog size per tick.
 * - Turn completion snaps immediately to the full `sourceText`.
 * - UTF-16 surrogate pairs are never split across reveal boundaries.
 */

// WHY: guards against huge frame jumps (backgrounded tabs) or non-finite inputs skewing pacing math.
export const MAX_TICK_ELAPSED_MS = 250;
// WHY: minimum smooth cadence when backlog is small so short deltas still finish briskly.
export const DEFAULT_MIN_CHARS_PER_SEC = 60;
// WHY: proportional catch-up gain (chars/sec per buffered backlog char; ~300 ms time constant).
export const DEFAULT_PROPORTIONAL_GAIN_PER_SEC = 3.2;
// WHY: upper bound on single-second reveal velocity to keep frame updates smooth under giant bursts.
export const DEFAULT_MAX_CHARS_PER_SEC = 4_800;
// WHY: caps tracked message entries in PacedRevealScheduler to prevent unbounded memory growth.
export const DEFAULT_MAX_TRACKED_MESSAGES = 256;

export type PacedRevealPhase = 'settled' | 'caught_up' | 'pacing';

export interface PacedRevealConfig {
  readonly minCharsPerSec: number;
  readonly proportionalGainPerSec: number;
  readonly maxCharsPerSec: number;
}

export const DEFAULT_PACED_REVEAL_CONFIG: PacedRevealConfig = Object.freeze({
  minCharsPerSec: DEFAULT_MIN_CHARS_PER_SEC,
  proportionalGainPerSec: DEFAULT_PROPORTIONAL_GAIN_PER_SEC,
  maxCharsPerSec: DEFAULT_MAX_CHARS_PER_SEC,
});

export interface PacedRevealState {
  readonly sourceText: string;
  readonly revealedChars: number;
  readonly carryChars: number;
  readonly isStreaming: boolean;
  readonly phase: PacedRevealPhase;
}

function assertNever(value: never): never {
  throw new Error(`Unhandled PacedRevealPhase: ${String(value)}`);
}

function isHighSurrogate(codeUnit: number): boolean {
  return codeUnit >= 0xd800 && codeUnit <= 0xdbff;
}

function isLowSurrogate(codeUnit: number): boolean {
  return codeUnit >= 0xdc00 && codeUnit <= 0xdfff;
}

/**
 * Ensures `offset` never lands between a high surrogate and its trailing low surrogate.
 * Advances by 1 code unit to include the complete character when possible.
 */
export function alignSurrogateBoundary(text: string, offset: number): number {
  if (!Number.isFinite(offset)) {
    return offset === Number.POSITIVE_INFINITY ? text.length : 0;
  }
  const clamped = Math.max(0, Math.min(text.length, Math.trunc(offset)));
  if (clamped > 0 && clamped < text.length) {
    if (isHighSurrogate(text.charCodeAt(clamped - 1)) && isLowSurrogate(text.charCodeAt(clamped))) {
      return clamped + 1;
    }
  }
  return clamped;
}

function commonPrefixLength(a: string, b: string, limit: number): number {
  const max = Math.min(limit, a.length, b.length);
  let i = 0;
  while (i < max && a.charCodeAt(i) === b.charCodeAt(i)) {
    i += 1;
  }
  // Never split a surrogate pair when backing up on a rewrite.
  if (i > 0 && i < b.length && isHighSurrogate(b.charCodeAt(i - 1)) && isLowSurrogate(b.charCodeAt(i))) {
    return i - 1;
  }
  return i;
}

function sanitizeConfig(config?: Partial<PacedRevealConfig>): PacedRevealConfig {
  const minRaw = config?.minCharsPerSec ?? DEFAULT_PACED_REVEAL_CONFIG.minCharsPerSec;
  const gainRaw = config?.proportionalGainPerSec ?? DEFAULT_PACED_REVEAL_CONFIG.proportionalGainPerSec;
  const maxRaw = config?.maxCharsPerSec ?? DEFAULT_PACED_REVEAL_CONFIG.maxCharsPerSec;

  const minCharsPerSec = Number.isFinite(minRaw) && minRaw > 0 ? minRaw : DEFAULT_MIN_CHARS_PER_SEC;
  const proportionalGainPerSec = Number.isFinite(gainRaw) && gainRaw >= 0 ? gainRaw : DEFAULT_PROPORTIONAL_GAIN_PER_SEC;
  const maxCharsPerSec =
    Number.isFinite(maxRaw) && maxRaw > 0
      ? Math.max(minCharsPerSec, maxRaw)
      : Math.max(minCharsPerSec, DEFAULT_MAX_CHARS_PER_SEC);

  return { minCharsPerSec, proportionalGainPerSec, maxCharsPerSec };
}

/**
 * Computes the reveal velocity (UTF-16 code units / second) proportional to current backlog.
 */
export function computePacedRevealRate(backlog: number, config?: Partial<PacedRevealConfig>): number {
  if (!Number.isFinite(backlog) || backlog <= 0) {
    return 0;
  }
  const cfg = sanitizeConfig(config);
  const raw = cfg.minCharsPerSec + backlog * cfg.proportionalGainPerSec;
  return Math.min(cfg.maxCharsPerSec, Math.max(cfg.minCharsPerSec, raw));
}

/**
 * Creates the initial reveal state for a message's first display.
 * Renders the full initial text immediately with zero pacing delay.
 */
export function createPacedRevealState(initialText: string, isStreaming: boolean): PacedRevealState {
  const revealedChars = initialText.length;
  return {
    sourceText: initialText,
    revealedChars,
    carryChars: 0,
    isStreaming,
    phase: isStreaming ? 'caught_up' : 'settled',
  };
}

/**
 * Updates state when the underlying store's `sourceText` or streaming flag changes.
 * On turn end (`isStreaming === false`), snaps immediately to the full `sourceText`.
 */
export function syncPacedRevealSource(
  state: PacedRevealState,
  nextSourceText: string,
  isStreaming: boolean
): PacedRevealState {
  if (!isStreaming) {
    if (
      !state.isStreaming &&
      state.phase === 'settled' &&
      state.sourceText === nextSourceText &&
      state.revealedChars === nextSourceText.length &&
      state.carryChars === 0
    ) {
      return state;
    }
    return {
      sourceText: nextSourceText,
      revealedChars: nextSourceText.length,
      carryChars: 0,
      isStreaming: false,
      phase: 'settled',
    };
  }

  if (state.sourceText === nextSourceText && state.isStreaming) {
    return state;
  }

  const revealedChars =
    state.revealedChars === 0
      ? 0
      : nextSourceText.length >= state.revealedChars &&
          nextSourceText.startsWith(state.sourceText.slice(0, state.revealedChars))
        ? state.revealedChars
        : commonPrefixLength(state.sourceText, nextSourceText, state.revealedChars);

  const backlog = nextSourceText.length - revealedChars;
  const phase: PacedRevealPhase = backlog > 0 ? 'pacing' : 'caught_up';

  return {
    sourceText: nextSourceText,
    revealedChars,
    carryChars: backlog > 0 ? state.carryChars : 0,
    isStreaming: true,
    phase,
  };
}

/**
 * Immediately snaps a state to full `sourceText` (used on turn end or interrupt).
 */
export function snapPacedReveal(state: PacedRevealState): PacedRevealState {
  if (state.phase === 'settled' && state.revealedChars === state.sourceText.length && state.carryChars === 0) {
    return state;
  }
  return {
    sourceText: state.sourceText,
    revealedChars: state.sourceText.length,
    carryChars: 0,
    isStreaming: false,
    phase: 'settled',
  };
}

/**
 * Advances the reveal slice by `elapsedMs` proportionally to remaining backlog.
 */
export function stepPacedReveal(
  state: PacedRevealState,
  elapsedMs: number,
  config?: Partial<PacedRevealConfig>
): PacedRevealState {
  switch (state.phase) {
    case 'settled':
    case 'caught_up':
      return state;
    case 'pacing': {
      const backlog = state.sourceText.length - state.revealedChars;
      if (backlog <= 0) {
        return {
          ...state,
          revealedChars: state.sourceText.length,
          carryChars: 0,
          phase: state.isStreaming ? 'caught_up' : 'settled',
        };
      }
      if (!Number.isFinite(elapsedMs) || elapsedMs <= 0) {
        return state;
      }
      const clampedMs = Math.min(MAX_TICK_ELAPSED_MS, elapsedMs);
      const rate = computePacedRevealRate(backlog, config);
      const exactDelta = (rate * clampedMs) / 1_000 + state.carryChars;
      const wholeChars = Math.floor(exactDelta);
      const nextCarry = exactDelta - wholeChars;

      if (wholeChars <= 0) {
        return {
          ...state,
          carryChars: nextCarry,
        };
      }

      const nextRevealed = alignSurrogateBoundary(state.sourceText, state.revealedChars + wholeChars);
      const reachedEnd = nextRevealed >= state.sourceText.length;
      return {
        ...state,
        revealedChars: reachedEnd ? state.sourceText.length : nextRevealed,
        carryChars: reachedEnd ? 0 : nextCarry,
        phase: reachedEnd ? (state.isStreaming ? 'caught_up' : 'settled') : 'pacing',
      };
    }
    default:
      return assertNever(state.phase);
  }
}

/**
 * Returns the currently exposed slice without touching or mutating `state.sourceText`.
 */
export function getPacedVisibleText(state: PacedRevealState): string {
  if (state.revealedChars >= state.sourceText.length) {
    return state.sourceText;
  }
  return state.sourceText.slice(0, state.revealedChars);
}

export interface PacedRevealTickResult {
  readonly changedIds: readonly string[];
  readonly hasPendingBacklog: boolean;
}

/**
 * Pure multi-message coordinator keeping bounded reveal state per message ID.
 * Does not schedule timers or touch the DOM; callers drive `tick(elapsedMs)`.
 */
export class PacedRevealScheduler {
  private readonly entries = new Map<string, PacedRevealState>();
  private readonly config: PacedRevealConfig;
  private readonly maxEntries: number;

  constructor(options?: { config?: Partial<PacedRevealConfig>; maxEntries?: number }) {
    this.config = sanitizeConfig(options?.config);
    const maxRaw = options?.maxEntries ?? DEFAULT_MAX_TRACKED_MESSAGES;
    this.maxEntries = Number.isInteger(maxRaw) && maxRaw >= 1 ? maxRaw : DEFAULT_MAX_TRACKED_MESSAGES;
  }

  get size(): number {
    return this.entries.size;
  }

  /**
   * Synchronizes one message with its raw store text.
   * On first observation of `id`, displays `sourceText` immediately without pacing.
   */
  syncMessage(id: string, sourceText: string, isStreaming: boolean): PacedRevealState {
    const existing = this.entries.get(id);
    const next = existing
      ? syncPacedRevealSource(existing, sourceText, isStreaming)
      : createPacedRevealState(sourceText, isStreaming);

    // Refresh insertion order for LRU eviction.
    this.entries.delete(id);
    this.entries.set(id, next);
    this.evictIfNeeded(id);
    return next;
  }

  /**
   * Snaps one message (if `id` is provided) or all active streaming messages on turn end.
   */
  endTurn(id?: string): readonly string[] {
    const changed: string[] = [];
    if (id !== undefined) {
      const existing = this.entries.get(id);
      if (!existing) return changed;
      const snapped = snapPacedReveal(existing);
      if (snapped !== existing) {
        this.entries.set(id, snapped);
        changed.push(id);
      }
      return changed;
    }

    for (const [key, entry] of this.entries) {
      const snapped = snapPacedReveal(entry);
      if (snapped !== entry) {
        this.entries.set(key, snapped);
        changed.push(key);
      }
    }
    return changed;
  }

  /**
   * Advances all pacing entries by `elapsedMs`.
   */
  tick(elapsedMs: number): PacedRevealTickResult {
    const changedIds: string[] = [];
    let hasPendingBacklog = false;

    for (const [id, entry] of this.entries) {
      if (entry.phase !== 'pacing') {
        continue;
      }
      const next = stepPacedReveal(entry, elapsedMs, this.config);
      if (next !== entry) {
        this.entries.set(id, next);
        if (next.revealedChars !== entry.revealedChars || next.phase !== entry.phase) {
          changedIds.push(id);
        }
      }
      if (next.phase === 'pacing') {
        hasPendingBacklog = true;
      }
    }

    return { changedIds, hasPendingBacklog };
  }

  hasPendingBacklog(): boolean {
    for (const entry of this.entries.values()) {
      if (entry.phase === 'pacing') {
        return true;
      }
    }
    return false;
  }

  getState(id: string): PacedRevealState | undefined {
    return this.entries.get(id);
  }

  getVisibleText(id: string): string {
    const entry = this.entries.get(id);
    return entry ? getPacedVisibleText(entry) : '';
  }

  getRawText(id: string): string {
    return this.entries.get(id)?.sourceText ?? '';
  }

  deleteMessage(id: string): boolean {
    return this.entries.delete(id);
  }

  clear(): void {
    this.entries.clear();
  }

  private evictIfNeeded(protectedId: string): void {
    if (this.entries.size <= this.maxEntries) {
      return;
    }
    // Prefer evicting settled entries first, then oldest non-protected entry.
    for (const [key, entry] of this.entries) {
      if (this.entries.size <= this.maxEntries) break;
      if (key === protectedId || entry.phase !== 'settled') continue;
      this.entries.delete(key);
    }
    for (const key of this.entries.keys()) {
      if (this.entries.size <= this.maxEntries) break;
      if (key === protectedId) continue;
      this.entries.delete(key);
    }
  }
}
