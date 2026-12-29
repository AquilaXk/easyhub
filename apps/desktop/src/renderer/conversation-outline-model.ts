import type { TranscriptRowModel } from './transcript-rows';
import { transcriptRowArchived } from './transcript-rows';

// WHY: Caps the minimap rail at 24 ticks so long transcripts stay scannable and DOM-bounded.
export const MAX_OUTLINE_TICKS = 24;

// WHY: Auto-hides the minimap on short conversations so simple exchanges keep an uncluttered reading frame.
export const MIN_OUTLINE_TURNS = 4;

// WHY: Bounds chapter preview labels so the hover/focus popover never overflows narrow panes.
export const MAX_OUTLINE_PREVIEW_CHARS = 72;

// WHY: Minimum and maximum normalized bar widths keep visual density proportional without tiny invisible ticks.
const MIN_TICK_SCALE = 0.45;
const MAX_TICK_SCALE = 1;

export interface OutlineTick {
  readonly id: string;
  readonly tickIndex: number;
  readonly turnNumber: number;
  readonly totalTurns: number;
  readonly rowIndex: number;
  readonly preview: string;
  readonly barScale: number;
  readonly archived: boolean;
}

interface RawTurnChapter {
  readonly id: string;
  readonly turnNumber: number;
  readonly rowIndex: number;
  readonly preview: string;
  readonly archived: boolean;
  weight: number;
}

function normalizeInlineText(raw: unknown): string {
  if (typeof raw !== 'string') return '';
  return raw.replace(/\s+/g, ' ').trim();
}

export function truncateOutlinePreview(text: string, maxChars = MAX_OUTLINE_PREVIEW_CHARS): string {
  const clean = normalizeInlineText(text);
  if (clean.length <= maxChars) return clean;
  return `${clean.slice(0, Math.max(1, maxChars - 1)).trimEnd()}…`;
}

/** Extracts a readable single-line label for a UserMessage transcript row. */
export function extractOutlinePreview(row: TranscriptRowModel, turnNumber: number): string {
  if (row._tag !== 'UserMessage') return '';
  const item = row.item;
  const candidate =
    normalizeInlineText(item.displayText) ||
    normalizeInlineText(item.text) ||
    normalizeInlineText(item.label) ||
    normalizeInlineText(item.detail);
  return candidate ? truncateOutlinePreview(candidate) : `#${turnNumber}`;
}

/** Projects transcript rows into at most `maxTicks` (default 24) chapter ticks in a single O(N) pass.
 *  Returns an empty array when the conversation has fewer than `minTurns` (default 4) user turns. */
export function buildConversationOutline(
  rows: readonly TranscriptRowModel[],
  { maxTicks = MAX_OUTLINE_TICKS, minTurns = MIN_OUTLINE_TURNS }: { maxTicks?: number; minTurns?: number } = {}
): OutlineTick[] {
  const cappedMax = Math.max(2, Math.min(MAX_OUTLINE_TICKS, Math.floor(maxTicks)));
  const chapters: RawTurnChapter[] = [];
  for (let index = 0; index < rows.length; index += 1) {
    const row = rows[index];
    if (!row) continue;
    if (row._tag === 'UserMessage' && row.item?.pending !== true) {
      const turnNumber = chapters.length + 1;
      chapters.push({
        id: row.key,
        turnNumber,
        rowIndex: index,
        preview: extractOutlinePreview(row, turnNumber),
        archived: transcriptRowArchived(row),
        weight: Math.max(1, normalizeInlineText(row.item?.text).length / 40),
      });
    } else if (chapters.length > 0 && row._tag !== 'TurnGap') {
      const last = chapters[chapters.length - 1];
      if (last) last.weight += row._tag === 'ToolActivity' ? 1.5 : 1;
    }
  }
  const totalTurns = chapters.length;
  if (totalTurns < minTurns) return [];

  let sampled: RawTurnChapter[];
  if (totalTurns <= cappedMax) {
    sampled = chapters;
  } else {
    sampled = [];
    const seen = new Set<number>();
    for (let slot = 0; slot < cappedMax; slot += 1) {
      const rawIndex = Math.round((slot * (totalTurns - 1)) / (cappedMax - 1));
      if (!seen.has(rawIndex)) {
        seen.add(rawIndex);
        const chapter = chapters[rawIndex];
        if (chapter) sampled.push(chapter);
      }
    }
  }

  let maxWeight = 1;
  for (const chapter of sampled) {
    if (chapter.weight > maxWeight) maxWeight = chapter.weight;
  }

  return sampled.map((chapter, tickIndex) => ({
    id: chapter.id,
    tickIndex,
    turnNumber: chapter.turnNumber,
    totalTurns,
    rowIndex: chapter.rowIndex,
    preview: chapter.preview,
    barScale: Number(
      (MIN_TICK_SCALE + (Math.min(chapter.weight, maxWeight) / maxWeight) * (MAX_TICK_SCALE - MIN_TICK_SCALE)).toFixed(
        3
      )
    ),
    archived: chapter.archived,
  }));
}

/** Binary search for the active tick covering `visibleRowIndex`. */
export function activeOutlineTickIndex(ticks: readonly OutlineTick[], visibleRowIndex: number): number {
  if (ticks.length === 0) return -1;
  if (visibleRowIndex <= ticks[0].rowIndex) return 0;
  let low = 0;
  let high = ticks.length - 1;
  while (low < high) {
    const mid = (low + high + 1) >> 1;
    if (ticks[mid].rowIndex <= visibleRowIndex) low = mid;
    else high = mid - 1;
  }
  return low;
}

export type PromptRailNavDirection = 'prev' | 'next';

/** Recognizes prompt-navigation shortcuts:
 *  - `Alt+ArrowUp` / `Alt+ArrowDown` on all platforms
 *  - `Cmd+Option+ArrowUp` / `Cmd+Option+ArrowDown` on macOS */
export function isPromptRailNavigationShortcut(
  event: { key: string; altKey?: boolean; metaKey?: boolean; ctrlKey?: boolean; shiftKey?: boolean },
  isMac?: boolean
): PromptRailNavDirection | null {
  if (event.ctrlKey || event.shiftKey || !event.altKey) return null;
  if (event.key !== 'ArrowUp' && event.key !== 'ArrowDown') return null;
  const mac =
    isMac ??
    (typeof navigator !== 'undefined' && /mac|iphone|ipad|ipod/i.test(navigator.platform || navigator.userAgent || ''));
  if (event.metaKey && !mac) return null;
  return event.key === 'ArrowUp' ? 'prev' : 'next';
}

/** Finds the row index of the previous or next settled user prompt relative to `currentRowIndex`. */
export function adjacentPromptRowIndex(
  rows: readonly TranscriptRowModel[],
  currentRowIndex: number,
  direction: PromptRailNavDirection
): number {
  const promptIndexes: number[] = [];
  for (let index = 0; index < rows.length; index += 1) {
    const row = rows[index];
    if (row?._tag === 'UserMessage' && row.item?.pending !== true) {
      promptIndexes.push(index);
    }
  }
  if (promptIndexes.length === 0) return -1;
  if (direction === 'prev') {
    for (let i = promptIndexes.length - 1; i >= 0; i -= 1) {
      if ((promptIndexes[i] as number) < currentRowIndex) return promptIndexes[i] as number;
    }
    return promptIndexes[0] as number;
  }
  for (let i = 0; i < promptIndexes.length; i += 1) {
    if ((promptIndexes[i] as number) > currentRowIndex) return promptIndexes[i] as number;
  }
  return promptIndexes.at(-1) as number;
}
