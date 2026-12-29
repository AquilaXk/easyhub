import { useEffect, useState } from 'react';
import type { TranscriptItem } from './desktop-types';
import { safeLocalStorage } from './local-storage';
import type { TranscriptRowModel } from './transcript-rows';

/** How a turn's work lines are arranged in the transcript:
 *  - `full` (default): show a collapsible work-line above each text block.
 *  - `concise`: collapse a turn's ongoing/completed work into a single live work-line
 *    directly above the newest text block of that turn. */
export type ReplyStyle = 'full' | 'concise';

export const DEFAULT_REPLY_STYLE: ReplyStyle = 'full';
const STORAGE_KEY = 'easyhub.desktop.reply-style.v1';
const CHANGE_EVENT = 'easyhub:reply-style';

function normalizeReplyStyle(raw: unknown): ReplyStyle {
  return raw === 'concise' ? 'concise' : 'full';
}

export function getReplyStyle(): ReplyStyle {
  try {
    return normalizeReplyStyle(safeLocalStorage()?.getItem(STORAGE_KEY));
  } catch {
    return DEFAULT_REPLY_STYLE;
  }
}

export function setReplyStyle(style: ReplyStyle): void {
  const next = normalizeReplyStyle(style);
  try {
    safeLocalStorage()?.setItem(STORAGE_KEY, next);
  } catch {
    // Storage-less hosts keep the in-memory preference only via event broadcast.
  }
  if (typeof window !== 'undefined' && typeof window.dispatchEvent === 'function') {
    window.dispatchEvent(new window.CustomEvent(CHANGE_EVENT, { detail: next }));
  }
}

export function useReplyStyle(): ReplyStyle {
  const [style, setStyle] = useState<ReplyStyle>(getReplyStyle);
  useEffect(() => {
    const sync = () => setStyle(getReplyStyle());
    const onCustom = (event: Event) => {
      const detail = (event as CustomEvent<unknown>).detail;
      if (detail === 'full' || detail === 'concise') setStyle(detail);
      else sync();
    };
    const onStorage = (event: StorageEvent) => {
      if (event.key === STORAGE_KEY || event.key === null) sync();
    };
    window.addEventListener(CHANGE_EVENT, onCustom);
    window.addEventListener('storage', onStorage);
    return () => {
      window.removeEventListener(CHANGE_EVENT, onCustom);
      window.removeEventListener('storage', onStorage);
    };
  }, []);
  return style;
}

function assertNever(value: never): never {
  throw new Error(`Unexpected reply style: ${String(value)}`);
}

/** Projects transcript rows according to the user's `replyStyle` preference.
 *  - `full`: identity (returns the exact input array with zero allocation).
 *  - `concise`: within each turn, merges all `ToolActivity` groups into a single
 *    live work-line positioned immediately above the newest assistant text block
 *    of that turn (or at the turn's tool position when no assistant text exists yet). */
export function projectReplyStyleRows(
  rows: readonly TranscriptRowModel[],
  style: ReplyStyle
): readonly TranscriptRowModel[] {
  switch (style) {
    case 'full':
      return rows;
    case 'concise':
      return collapseConciseToolRows(rows);
    default:
      return assertNever(style);
  }
}

function collapseConciseToolRows(rows: readonly TranscriptRowModel[]): readonly TranscriptRowModel[] {
  // Fast path: if no turn has any ToolActivity rows, return the original array untouched.
  let hasToolRow = false;
  for (let i = 0; i < rows.length; i += 1) {
    if (rows[i]?._tag === 'ToolActivity') {
      hasToolRow = true;
      break;
    }
  }
  if (!hasToolRow) return rows;

  // Group contiguous segments by turnKey (respecting TurnGap boundaries).
  const out: TranscriptRowModel[] = [];
  let index = 0;
  let changed = false;

  while (index < rows.length) {
    const startRow = rows[index] as TranscriptRowModel;
    if (startRow._tag === 'TurnGap') {
      out.push(startRow);
      index += 1;
      continue;
    }
    const turnKey = startRow.turnKey;
    let end = index + 1;
    while (end < rows.length && rows[end]?._tag !== 'TurnGap' && rows[end]?.turnKey === turnKey) {
      end += 1;
    }

    // Collect tool activity rows and find the newest assistant text row in this turn slice.
    const toolIndexes: number[] = [];
    let newestAssistantTextIndex = -1;
    for (let cursor = index; cursor < end; cursor += 1) {
      const row = rows[cursor] as TranscriptRowModel;
      if (row._tag === 'ToolActivity') {
        toolIndexes.push(cursor);
      } else if (row._tag === 'AssistantPart' && row.item.kind === 'assistant') {
        newestAssistantTextIndex = cursor;
      }
    }

    // Nothing to merge or reposition if there are no tool rows, or only one tool row
    // already immediately preceding the newest assistant text block (or no assistant text).
    if (
      toolIndexes.length === 0 ||
      (toolIndexes.length === 1 && (newestAssistantTextIndex < 0 || toolIndexes[0] === newestAssistantTextIndex - 1))
    ) {
      for (let cursor = index; cursor < end; cursor += 1) {
        out.push(rows[cursor] as TranscriptRowModel);
      }
      index = end;
      continue;
    }

    changed = true;
    const mergedItems: TranscriptItem[] = [];
    let anyOpen = false;
    let canonicalKey = '';
    for (const toolIdx of toolIndexes) {
      const toolRow = rows[toolIdx] as Extract<TranscriptRowModel, { _tag: 'ToolActivity' }>;
      if (!canonicalKey) canonicalKey = toolRow.key;
      if (toolRow.open) anyOpen = true;
      for (const item of toolRow.items) mergedItems.push(item);
    }

    const mergedRow: Extract<TranscriptRowModel, { _tag: 'ToolActivity' }> = {
      _tag: 'ToolActivity',
      key: `${canonicalKey}:concise`,
      turnKey,
      items: mergedItems,
      ...(anyOpen ? { open: true } : {}),
    };

    const insertBefore = newestAssistantTextIndex >= 0 ? newestAssistantTextIndex : toolIndexes[0];
    let placedMerged = false;
    for (let cursor = index; cursor < end; cursor += 1) {
      const row = rows[cursor] as TranscriptRowModel;
      if (cursor === insertBefore && !placedMerged) {
        out.push(mergedRow);
        placedMerged = true;
      }
      if (row._tag === 'ToolActivity') continue;
      out.push(row);
    }
    if (!placedMerged) out.push(mergedRow);
    index = end;
  }

  return changed ? out : rows;
}
