import { constants as osConstants, setPriority } from 'node:os';

/** Win32 SetPriorityClass constants for pointer-watcher helper processes. */
export const WINDOWS_PRIORITY_CLASS = Object.freeze({
  NORMAL: 0x0000_0020,
  ABOVE_NORMAL: 0x0000_8000,
  HIGH: 0x0000_0080,
});

export type PointerWatcherPriorityLevel = 'normal' | 'above-normal' | 'high';

export interface PriorityElevationResult {
  readonly applied: boolean;
  readonly pid: number;
  readonly platform: NodeJS.Platform;
  readonly priority: number | null;
  readonly windowsPriorityClass: number | null;
  readonly reason: 'elevated' | 'restored' | 'permission-denied' | 'process-gone' | 'invalid-pid' | 'error';
  readonly errorCode?: string;
}

export interface PointerWatcherPriorityOptions {
  /** Target PID (`0` means the current process). Defaults to `0`. */
  readonly pid?: number;
  readonly level?: PointerWatcherPriorityLevel;
  readonly platform?: NodeJS.Platform;
  readonly setPriorityImpl?: (pid: number, priority: number) => void;
}

/** Maps a semantic priority level to its Node `os.setPriority` numeric value. */
export function resolveOsPriorityValue(level: PointerWatcherPriorityLevel): number {
  if (level === 'normal') return osConstants.priority.PRIORITY_NORMAL;
  if (level === 'high') return osConstants.priority.PRIORITY_HIGH;
  return osConstants.priority.PRIORITY_ABOVE_NORMAL;
}

/** Maps a semantic priority level to its Win32 `SetPriorityClass` constant. */
export function windowsPriorityClassFor(level: PointerWatcherPriorityLevel): number {
  if (level === 'normal') return WINDOWS_PRIORITY_CLASS.NORMAL;
  if (level === 'high') return WINDOWS_PRIORITY_CLASS.HIGH;
  return WINDOWS_PRIORITY_CLASS.ABOVE_NORMAL;
}

function classifyPriorityError(error: unknown): {
  reason: 'permission-denied' | 'process-gone' | 'error';
  errorCode?: string;
} {
  const code =
    typeof error === 'object' && error !== null && 'code' in error
      ? String((error as NodeJS.ErrnoException).code)
      : undefined;
  if (code === 'EACCES' || code === 'EPERM') {
    return { reason: 'permission-denied', errorCode: code };
  }
  if (code === 'ESRCH') {
    return { reason: 'process-gone', errorCode: code };
  }
  return { reason: 'error', ...(code ? { errorCode: code } : {}) };
}

/**
 * Safely elevates a Computer Use pointer-watcher worker/helper priority.
 * On Windows uses `PRIORITY_ABOVE_NORMAL` (matching `ABOVE_NORMAL_PRIORITY_CLASS`);
 * on macOS/Linux applies `os.setPriority` best-effort and never throws on `EACCES`/`EPERM`/`ESRCH`.
 */
export function elevatePointerWatcherPriority(options: PointerWatcherPriorityOptions = {}): PriorityElevationResult {
  const pid = options.pid ?? 0;
  const level = options.level ?? 'above-normal';
  const platform = options.platform ?? process.platform;
  const setPriorityImpl = options.setPriorityImpl ?? setPriority;
  const windowsPriorityClass = platform === 'win32' ? windowsPriorityClassFor(level) : null;

  if (!Number.isInteger(pid) || pid < 0) {
    return {
      applied: false,
      pid,
      platform,
      priority: null,
      windowsPriorityClass,
      reason: 'invalid-pid',
    };
  }

  const priority = resolveOsPriorityValue(level);
  try {
    setPriorityImpl(pid, priority);
    return {
      applied: true,
      pid,
      platform,
      priority,
      windowsPriorityClass,
      reason: level === 'normal' ? 'restored' : 'elevated',
    };
  } catch (error) {
    const classified = classifyPriorityError(error);
    return {
      applied: false,
      pid,
      platform,
      priority,
      windowsPriorityClass,
      reason: classified.reason,
      ...(classified.errorCode ? { errorCode: classified.errorCode } : {}),
    };
  }
}

/** Restores a pointer-watcher worker/helper back to normal OS scheduling priority without throwing. */
export function restorePointerWatcherPriority(
  options: Omit<PointerWatcherPriorityOptions, 'level'> = {}
): PriorityElevationResult {
  return elevatePointerWatcherPriority({ ...options, level: 'normal' });
}
