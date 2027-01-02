/** Debounces and rate-limits repeated OS/window focus requests per target so
 *  pages spamming focus never steal focus repeatedly or block agent/page
 *  lifecycle waiting for OS window activation. */

export type FocusRequestDecision = 'allowed' | 'debounced' | 'suppressed';

export interface FocusRequestOutcome {
  status: FocusRequestDecision;
  suppressedCount: number;
}

export interface FocusSpamGuardOptions {
  /** Minimum interval between accepted focus requests for the same target. */
  minIntervalMs?: number;
  /** Sliding window length used to detect burst focus spam. */
  windowMs?: number;
  /** Maximum admitted requests within `windowMs` before entering cooldown. */
  maxRequests?: number;
  /** Duration of spam suppression once `maxRequests` is exceeded. */
  cooldownMs?: number;
  /** Injectable clock for deterministic tests. */
  now?: () => number;
}

const DEFAULT_MIN_INTERVAL_MS = 150;
const DEFAULT_WINDOW_MS = 1_000;
const DEFAULT_MAX_REQUESTS = 3;
const DEFAULT_COOLDOWN_MS = 2_000;

interface TargetFocusState {
  lastAllowedAt: number;
  recentAttempts: number[];
  suppressedUntil: number;
  suppressedCount: number;
}

export interface FocusSpamGuard<Target = unknown> {
  /** Evaluate whether a focus request for `target` should proceed right now. */
  evaluate(target: Target): FocusRequestOutcome;
  /** Attempt to apply `applyFocus` synchronously if admitted; never awaits OS focus. */
  requestFocus(target: Target, applyFocus: () => void): FocusRequestOutcome;
  /** True while `target` is inside a focus-spam suppression cooldown. */
  isSuppressed(target: Target): boolean;
  /** True when the caller must NOT block waiting for OS window focus (either
   *  because `target` is spamming/suppressed or the host window cannot focus). */
  shouldSkipFocusWait(target: Target, isWindowFocused?: () => boolean): boolean;
  /** Clear tracked focus history for one target (e.g. on page close). */
  reset(target: Target): void;
  /** Clear all tracked targets. */
  clear(): void;
}

export function createFocusSpamGuard<Target = unknown>(options: FocusSpamGuardOptions = {}): FocusSpamGuard<Target> {
  const minIntervalMs = Math.max(0, options.minIntervalMs ?? DEFAULT_MIN_INTERVAL_MS);
  const windowMs = Math.max(1, options.windowMs ?? DEFAULT_WINDOW_MS);
  const maxRequests = Math.max(1, options.maxRequests ?? DEFAULT_MAX_REQUESTS);
  const cooldownMs = Math.max(0, options.cooldownMs ?? DEFAULT_COOLDOWN_MS);
  const clock = options.now ?? Date.now;
  const states = new Map<Target, TargetFocusState>();

  function getOrCreate(target: Target): TargetFocusState {
    let entry = states.get(target);
    if (!entry) {
      entry = {
        lastAllowedAt: Number.NEGATIVE_INFINITY,
        recentAttempts: [],
        suppressedUntil: Number.NEGATIVE_INFINITY,
        suppressedCount: 0,
      };
      states.set(target, entry);
    }
    return entry;
  }

  function pruneAttempts(entry: TargetFocusState, now: number): void {
    const cutoff = now - windowMs;
    while (entry.recentAttempts.length > 0 && entry.recentAttempts[0] <= cutoff) {
      entry.recentAttempts.shift();
    }
  }

  function evaluate(target: Target): FocusRequestOutcome {
    const now = clock();
    const entry = getOrCreate(target);
    pruneAttempts(entry, now);
    entry.recentAttempts.push(now);

    if (now < entry.suppressedUntil) {
      entry.suppressedCount += 1;
      return { status: 'suppressed', suppressedCount: entry.suppressedCount };
    }

    if (entry.recentAttempts.length > maxRequests) {
      entry.suppressedUntil = now + cooldownMs;
      entry.suppressedCount += 1;
      return { status: 'suppressed', suppressedCount: entry.suppressedCount };
    }

    if (now - entry.lastAllowedAt < minIntervalMs) {
      entry.suppressedCount += 1;
      return { status: 'debounced', suppressedCount: entry.suppressedCount };
    }

    entry.lastAllowedAt = now;
    return { status: 'allowed', suppressedCount: entry.suppressedCount };
  }

  function requestFocus(target: Target, applyFocus: () => void): FocusRequestOutcome {
    const outcome = evaluate(target);
    if (outcome.status === 'allowed') {
      try {
        applyFocus();
      } catch {
        /* target or window torn down during focus request */
      }
    }
    return outcome;
  }

  function isSuppressed(target: Target): boolean {
    const entry = states.get(target);
    if (!entry) return false;
    return clock() < entry.suppressedUntil;
  }

  function shouldSkipFocusWait(target: Target, isWindowFocused?: () => boolean): boolean {
    if (isSuppressed(target)) return true;
    const entry = states.get(target);
    if (entry) {
      const now = clock();
      pruneAttempts(entry, now);
      if (entry.recentAttempts.length >= maxRequests) return true;
    }
    if (isWindowFocused) {
      try {
        if (!isWindowFocused()) return true;
      } catch {
        return true;
      }
    }
    return false;
  }

  return {
    evaluate,
    requestFocus,
    isSuppressed,
    shouldSkipFocusWait,
    reset: (target: Target) => {
      states.delete(target);
    },
    clear: () => {
      states.clear();
    },
  };
}
