import { computerActionsWith } from '../shared/core-src/runtime/computer-bridge/actions.mjs';
import { MAX_COMPUTER_FOREGROUND_TEXT_CHARS } from '../shared/desktop-runtime/runtime/computer-bridge/limits.mjs';

/** Capture settle delay a command waits before it observes again, in ms. */
export const DEFAULT_CAPTURE_AFTER_DELAY_MS = 150;

export function computerNativeBinary(): string {
  const binary = process.env.EASYHUB_COMPUTER_BIN;
  if (!binary) {
    throw new Error(
      `computer_backend_unavailable: this build ships no easyhub-computer backend for ${process.platform}-${process.arch}`
    );
  }
  return binary;
}

export function computerNativeEnvironment(
  inputMarker: string | undefined,
  extra: Record<string, string> = {}
): NodeJS.ProcessEnv {
  return {
    ...process.env,
    EASYHUB_COMPUTER_INPUT_MARKER: inputMarker,
    EASYHUB_COMPUTER_READ_ACTIONS: computerActionsWith('nativeRead').join(','),
    EASYHUB_COMPUTER_RETAIN_REF_ACTIONS: computerActionsWith('retainNativeRefs').join(','),
    EASYHUB_COMPUTER_SEQUENCE_SETTLE_MS: String(DEFAULT_CAPTURE_AFTER_DELAY_MS),
    EASYHUB_COMPUTER_MAX_FOREGROUND_TEXT: String(MAX_COMPUTER_FOREGROUND_TEXT_CHARS),
    ...extra,
  };
}
