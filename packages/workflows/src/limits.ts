// WHY: fail-closed byte cap on untrusted declarative workflow JSON/YAML input.
export const MAX_YAML_BYTES = 256 * 1024;
// WHY: bounds nested mapping/sequence depth during declarative parsing to prevent stack overflow.
export const MAX_YAML_DEPTH = 32;
// WHY: bounds total AST/value nodes allocated during declarative parsing to prevent memory exhaustion.
export const MAX_YAML_NODES = 4_096;
// WHY: bounds maximum states per workflow graph to keep validation and runtime predictable.
export const MAX_STATES = 128;
// WHY: bounds outgoing transitions per state to prevent quadratic fan-out blowup.
export const MAX_TRANSITIONS_PER_STATE = 32;
// WHY: upper bound for explicit per-state loop counters in bounded cycles.
export const MAX_STEP_LOOPS = 100;
// WHY: fail-closed byte cap on a single expression string.
export const MAX_EXPR_BYTES = 4 * 1024;
// WHY: fail-closed token cap on a single tokenized expression.
export const MAX_EXPR_TOKENS = 512;
// WHY: fail-closed AST nesting depth cap for expression parsing and evaluation.
export const MAX_EXPR_DEPTH = 32;
// WHY: step budget across AST evaluation to defeat shared-DAG exponential blowup (Billion Laughs).
export const MAX_EVAL_STEPS = 1_000;
// WHY: fail-closed UTF-8 byte cap on rendered template output.
export const MAX_TEMPLATE_OUTPUT_BYTES = 64 * 1024;
// WHY: bounds synchronous state transitions per engine tick to prevent runaway loops.
export const MAX_TRANSITIONS_PER_TICK = 64;
// WHY: bounds durable delay/timeout durations to 365 days in milliseconds.
export const MAX_DURATION_MS = 365 * 24 * 60 * 60 * 1_000;
// WHY: bounds workflow/state identifier length.
export const MAX_STATE_ID_BYTES = 128;
// WHY: bounds subject key length for durable instance lookup.
export const MAX_SUBJECT_KEY_BYTES = 256;
// WHY: bounds transition history entries retained per durable instance snapshot.
export const MAX_HISTORY_ENTRIES = 1_024;
// WHY: bounds serialized snapshot payload size accepted during restoration.
export const MAX_SNAPSHOT_BYTES = 2 * 1024 * 1024;
// WHY: bounds durable instances accepted per snapshot during in-memory or serialized restoration.
export const MAX_SNAPSHOT_INSTANCES = 1_024;

export const FORBIDDEN_PROPERTY_KEYS: ReadonlySet<string> = new Set([
  '__proto__',
  'constructor',
  'prototype',
]);

/**
 * Computes exact UTF-8 byte length in pure ES2022 without Node/DOM globals.
 */
export function utf8ByteLength(text: string): number {
  let bytes = 0;
  for (let i = 0; i < text.length; i += 1) {
    const code = text.charCodeAt(i);
    if (code < 0x80) {
      bytes += 1;
    } else if (code < 0x800) {
      bytes += 2;
    } else if (code >= 0xd800 && code <= 0xdbff && i + 1 < text.length) {
      const next = text.charCodeAt(i + 1);
      if (next >= 0xdc00 && next <= 0xdfff) {
        bytes += 4;
        i += 1;
      } else {
        bytes += 3;
      }
    } else {
      bytes += 3;
    }
  }
  return bytes;
}
