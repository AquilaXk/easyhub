import { keptFrom } from './list-carry';
import type { TranscriptVirtualizer } from './transcript-list-geometry';
import type { TranscriptRowModel } from './transcript-rows';

/** Returns the first row index whose key or identity differs between `previous`
 *  and `next`. Leverages `keptFrom` (O(1) when `next` was carried from `previous`)
 *  and falls back to a linear prefix scan. */
export function firstChangedRowIndex(
  previous: readonly Pick<TranscriptRowModel, 'key'>[],
  next: readonly Pick<TranscriptRowModel, 'key'>[]
): number {
  if (previous === next) return next.length;
  const minLen = Math.min(previous.length, next.length);
  const carried = keptFrom(next, previous);
  let index = Math.min(carried, minLen);
  while (index < minLen && Object.is(previous[index]?.key, next[index]?.key)) {
    index += 1;
  }
  return index;
}

/** Detects how many rows (such as earlier messages or prepended date headers)
 *  were inserted at the start of `next` before `previous[0]`. Returns `0` when
 *  `next` is not a clean prefix-prepend of `previous`. */
export function detectPrependedPrefixCount(
  previous: readonly Pick<TranscriptRowModel, 'key'>[],
  next: readonly Pick<TranscriptRowModel, 'key'>[]
): number {
  if (previous.length === 0 || next.length <= previous.length) return 0;
  const firstKey = previous[0]?.key;
  if (firstKey === undefined) return 0;
  if (Object.is(next[0]?.key, firstKey)) return 0;
  const delta = next.length - previous.length;
  if (Object.is(next[delta]?.key, firstKey)) {
    const verifyCount = Math.min(4, previous.length);
    for (let i = 0; i < verifyCount; i += 1) {
      if (!Object.is(previous[i]?.key, next[delta + i]?.key)) return 0;
    }
    return delta;
  }
  return 0;
}

/** Computes the exact scroll offset adjustment needed to keep the reader's
 *  visual position steady when older rows/date headers prepend, a row above
 *  folds/unfolds, or an image finishes loading. */
export function computeScrollAnchorAdjustment({
  anchorKey,
  anchorOffsetBefore,
  rowsAfter,
  measurementsAfter,
  previousScrollTop,
  isAnchoredBottom,
}: {
  anchorKey: unknown;
  anchorOffsetBefore: number;
  rowsAfter: readonly Pick<TranscriptRowModel, 'key'>[];
  measurementsAfter: readonly { start: number; size: number }[];
  previousScrollTop: number;
  isAnchoredBottom: boolean;
}): { nextScrollTop: number; delta: number; anchorIndexAfter: number } {
  if (isAnchoredBottom) {
    return { nextScrollTop: previousScrollTop, delta: 0, anchorIndexAfter: -1 };
  }
  const anchorIndexAfter = rowsAfter.findIndex((row) => Object.is(row.key, anchorKey));
  if (anchorIndexAfter < 0) {
    return { nextScrollTop: previousScrollTop, delta: 0, anchorIndexAfter: -1 };
  }
  const measurement = measurementsAfter[anchorIndexAfter];
  if (!measurement) {
    return { nextScrollTop: previousScrollTop, delta: 0, anchorIndexAfter };
  }
  const nextScrollTop = Math.max(0, measurement.start - anchorOffsetBefore);
  return {
    nextScrollTop,
    delta: nextScrollTop - previousScrollTop,
    anchorIndexAfter,
  };
}

export interface IncrementalOffsetResult {
  readonly flat: Float64Array;
  readonly startIndex: number;
  readonly rebuiltCount: number;
  readonly totalSize: number;
}

/** Rebuilds row offsets `[start, size]` incrementally starting ONLY from
 *  `firstChangedIndex`. Entries `[0 .. firstChangedIndex - 1]` are preserved
 *  verbatim without re-reading sizes or recalculating prefix sums. */
export function rebuildFlatOffsetsIncremental({
  previousFlat,
  previousCount,
  count,
  firstChangedIndex,
  getSize,
  paddingStart = 0,
  gap = 0,
}: {
  previousFlat: Float64Array | null;
  previousCount: number;
  count: number;
  firstChangedIndex: number;
  getSize: (index: number) => number;
  paddingStart?: number;
  gap?: number;
}): IncrementalOffsetResult {
  if (count <= 0) {
    return {
      flat: previousFlat ?? new Float64Array(0),
      startIndex: 0,
      rebuiltCount: 0,
      totalSize: paddingStart,
    };
  }
  const safeStart =
    previousFlat && previousFlat.length >= Math.min(previousCount, firstChangedIndex) * 2
      ? Math.max(0, Math.min(firstChangedIndex, previousCount, count))
      : 0;

  const need = count * 2;
  let flat = previousFlat;
  if (!flat || flat.length < need) {
    const nextFlat = new Float64Array(need);
    if (flat && safeStart > 0) {
      nextFlat.set(flat.subarray(0, safeStart * 2));
    }
    flat = nextFlat;
  }

  let runningStart: number;
  if (safeStart === 0) {
    runningStart = paddingStart;
  } else {
    const prevIdx = safeStart - 1;
    runningStart = (flat[prevIdx * 2] ?? 0) + (flat[prevIdx * 2 + 1] ?? 0) + gap;
  }

  let rebuiltCount = 0;
  for (let i = safeStart; i < count; i += 1) {
    const size = getSize(i);
    flat[i * 2] = runningStart;
    flat[i * 2 + 1] = size;
    runningStart += size + gap;
    rebuiltCount += 1;
  }

  const lastIdx = count - 1;
  const totalSize = (flat[lastIdx * 2] ?? 0) + (flat[lastIdx * 2 + 1] ?? 0);
  return {
    flat,
    startIndex: safeStart,
    rebuiltCount,
    totalSize,
  };
}

interface VirtualCoreInternals {
  pendingMin: number | null;
  _flatMeasurements?: Float64Array | null;
  getMeasurementOptions: () => {
    count: number;
    paddingStart: number;
    scrollMargin: number;
    getItemKey: (index: number) => unknown;
    enabled: boolean;
    lanes: number;
    laneAssignmentMode: unknown;
    gap: number;
  };
}

const incrementalPatched = new WeakSet<TranscriptVirtualizer>();

/** Patches virtual-core's `getMeasurementOptions` so count/key changes that
 *  preserve a prefix `[0 .. firstChanged - 1]` set `pendingMin = firstChanged`
 *  instead of resetting `pendingMin = null` (which forced an O(N) rebuild from
 *  index 0 on every append or streaming update). */
export function installIncrementalMeasurementRebuild(
  instance: TranscriptVirtualizer,
  getFirstChanged: () => number
): void {
  if (incrementalPatched.has(instance)) return;
  incrementalPatched.add(instance);
  const core = instance as unknown as VirtualCoreInternals;
  const baseGetMeasurementOptions = core.getMeasurementOptions;
  if (typeof baseGetMeasurementOptions !== 'function') return;

  let prevSnapshot: {
    count: number;
    paddingStart: number;
    scrollMargin: number;
    enabled: boolean;
    lanes: number;
    gap: number;
  } | null = null;

  core.getMeasurementOptions = () => {
    const priorPending = core.pendingMin;
    const options = baseGetMeasurementOptions.call(core);
    const prior = prevSnapshot;
    const canKeepPrefix =
      prior !== null &&
      options.enabled &&
      prior.enabled &&
      options.lanes === 1 &&
      prior.lanes === 1 &&
      options.paddingStart === prior.paddingStart &&
      options.scrollMargin === prior.scrollMargin &&
      options.gap === prior.gap &&
      Boolean(core._flatMeasurements && core._flatMeasurements.length >= prior.count * 2);

    if (canKeepPrefix && core.pendingMin === null) {
      const changed = Math.max(0, Math.min(getFirstChanged(), prior.count, options.count));
      if (priorPending !== null) {
        core.pendingMin = Math.min(priorPending, changed);
      } else if (changed > 0) {
        core.pendingMin = changed;
      }
    }

    prevSnapshot = {
      count: options.count,
      paddingStart: options.paddingStart,
      scrollMargin: options.scrollMargin,
      enabled: options.enabled,
      lanes: options.lanes,
      gap: options.gap,
    };
    return options;
  };
}
