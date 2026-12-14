export const SPINNER_VERBS: readonly string[];
export const SPINNER_MODE_OVERRIDE_VERBS: Readonly<Record<string, string>>;
export const SPINNER_FRAMES: readonly string[];
export function spinnerVerbFor(startedAt?: number, now?: number, pool?: readonly string[]): string;
