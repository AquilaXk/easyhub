import { createContext } from 'react';
import type { TranscriptRowModel } from './transcript-rows';
import { resolveRowReasoning } from './transcript-reasoning-store';
import { asRecord, textOf } from './text-format';

export type TranscriptSearchSource = 'body' | 'reasoning' | 'tool';

export interface TranscriptSearchMatch {
  readonly id: string;
  readonly rowIndex: number;
  readonly rowKey: string;
  readonly source: TranscriptSearchSource;
  /** Zero-based occurrence index within `(rowIndex, source)` so long replies locate the exact match. */
  readonly occurrenceInSource: number;
  readonly offset: number;
  readonly length: number;
}

export type TranscriptSearchState =
  | { readonly kind: 'closed' }
  | {
      readonly kind: 'open';
      readonly query: string;
      readonly activeMatchIndex: number;
      readonly caseSensitive: boolean;
    };

export function assertNeverSearchState(value: never): never {
  throw new Error(`Unexpected transcript search state: ${String(value)}`);
}

export type TranscriptSearchAction =
  | { readonly type: 'open'; readonly initialQuery?: string }
  | { readonly type: 'close' }
  | { readonly type: 'set-query'; readonly query: string }
  | { readonly type: 'toggle-case' }
  | { readonly type: 'step'; readonly delta: 1 | -1; readonly totalMatches: number };

export function reduceTranscriptSearch(
  state: TranscriptSearchState,
  action: TranscriptSearchAction
): TranscriptSearchState {
  switch (action.type) {
    case 'open':
      if (state.kind === 'open') {
        return action.initialQuery !== undefined && action.initialQuery !== state.query
          ? { ...state, query: action.initialQuery, activeMatchIndex: 0 }
          : state;
      }
      return {
        kind: 'open',
        query: action.initialQuery ?? '',
        activeMatchIndex: 0,
        caseSensitive: false,
      };
    case 'close':
      return { kind: 'closed' };
    case 'set-query':
      if (state.kind !== 'open') return state;
      return { ...state, query: action.query, activeMatchIndex: 0 };
    case 'toggle-case':
      if (state.kind !== 'open') return state;
      return { ...state, caseSensitive: !state.caseSensitive, activeMatchIndex: 0 };
    case 'step': {
      if (state.kind !== 'open') return state;
      if (action.totalMatches <= 0) return { ...state, activeMatchIndex: 0 };
      const next = (state.activeMatchIndex + action.delta + action.totalMatches) % action.totalMatches;
      return { ...state, activeMatchIndex: next };
    }
    default:
      return assertNeverSearchState(action);
  }
}

export interface TranscriptSearchContextValue {
  readonly query: string;
  readonly caseSensitive: boolean;
  readonly activeMatch: TranscriptSearchMatch | null;
  readonly reasoningRowKeysWithMatches: ReadonlySet<string>;
}

const EMPTY_SET: ReadonlySet<string> = new Set();

export const DEFAULT_TRANSCRIPT_SEARCH_CONTEXT: TranscriptSearchContextValue = {
  query: '',
  caseSensitive: false,
  activeMatch: null,
  reasoningRowKeysWithMatches: EMPTY_SET,
};

export const TranscriptSearchContext = createContext<TranscriptSearchContextValue>(DEFAULT_TRANSCRIPT_SEARCH_CONTEXT);

/** True for `Ctrl+F` (all platforms) or `Cmd+F` (macOS), without Alt or Shift. */
export function isTranscriptFindShortcut(
  event: { key: string; ctrlKey?: boolean; metaKey?: boolean; altKey?: boolean; shiftKey?: boolean },
  isMac?: boolean
): boolean {
  if (event.altKey || event.shiftKey) return false;
  if (String(event.key || '').toLowerCase() !== 'f') return false;
  const mac =
    isMac ??
    (typeof navigator !== 'undefined' && /mac|iphone|ipad|ipod/i.test(navigator.platform || navigator.userAgent || ''));
  return mac
    ? Boolean(event.metaKey || event.ctrlKey) && !(event.metaKey && event.ctrlKey)
    : Boolean(event.ctrlKey && !event.metaKey);
}

function collectMatchesInText(
  haystack: string,
  needle: string,
  caseSensitive: boolean,
  rowIndex: number,
  rowKey: string,
  source: TranscriptSearchSource,
  out: TranscriptSearchMatch[]
): void {
  if (!haystack || !needle) return;
  const searchIn = caseSensitive ? haystack : haystack.toLowerCase();
  const target = caseSensitive ? needle : needle.toLowerCase();
  if (!target) return;
  let cursor = 0;
  let occurrence = 0;
  while (cursor <= searchIn.length - target.length) {
    const found = searchIn.indexOf(target, cursor);
    if (found === -1) break;
    out.push({
      id: `${rowKey}:${source}:${occurrence}:${found}`,
      rowIndex,
      rowKey,
      source,
      occurrenceInSource: occurrence,
      offset: found,
      length: target.length,
    });
    occurrence += 1;
    cursor = found + Math.max(1, target.length);
  }
}

function toolActivitySearchText(items: readonly Record<string, unknown>[]): string {
  const chunks: string[] = [];
  for (const item of items) {
    const record = asRecord(item);
    if (!record) continue;
    const parts = [record.name, record.label, record.detail, record.text, record.args, record.result, record.rawResult];
    for (const part of parts) {
      if (part == null) continue;
      const value = typeof part === 'string' ? part : textOf(part);
      if (value.trim()) chunks.push(value);
    }
  }
  return chunks.join('\n');
}

/** Searches loaded transcript rows — including user prompts, assistant markdown/code
 *  blocks, tool call summaries/outputs, error messages, and folded reasoning blocks. */
export function findTranscriptMatches(
  rows: readonly TranscriptRowModel[],
  query: string,
  options: {
    sessionId?: string;
    caseSensitive?: boolean;
  } = {}
): TranscriptSearchMatch[] {
  const needle = query.trim();
  if (!needle) return [];
  const caseSensitive = Boolean(options.caseSensitive);
  const sessionId = options.sessionId ?? '';
  const matches: TranscriptSearchMatch[] = [];

  for (let rowIndex = 0; rowIndex < rows.length; rowIndex += 1) {
    const row = rows[rowIndex];
    if (!row) continue;
    switch (row._tag) {
      case 'TurnGap':
      case 'Thinking':
        break;
      case 'UserMessage': {
        const text = String(row.item.displayText || row.item.text || '');
        collectMatchesInText(text, needle, caseSensitive, rowIndex, row.key, 'body', matches);
        break;
      }
      case 'AssistantPart': {
        const reasoning = resolveRowReasoning(sessionId, row.item, {
          completion: row.completion,
          rowKey: row.key,
          turnKey: row.turnKey,
          allowTurnFallback: Boolean(row.completion),
        });
        if (reasoning?.text) {
          collectMatchesInText(reasoning.text, needle, caseSensitive, rowIndex, row.key, 'reasoning', matches);
        }
        const body = String(row.item.text || row.item.detail || row.item.label || '');
        collectMatchesInText(body, needle, caseSensitive, rowIndex, row.key, 'body', matches);
        break;
      }
      case 'ToolActivity': {
        const text = toolActivitySearchText(row.items);
        collectMatchesInText(text, needle, caseSensitive, rowIndex, row.key, 'tool', matches);
        break;
      }
      case 'Error': {
        const reasoning = resolveRowReasoning(sessionId, row.item, {
          rowKey: row.key,
          turnKey: row.turnKey,
          allowTurnFallback: true,
        });
        if (reasoning?.text) {
          collectMatchesInText(reasoning.text, needle, caseSensitive, rowIndex, row.key, 'reasoning', matches);
        }
        const errorText = row.failures
          .map(({ item }) =>
            String(item?.errorDetails || item?.detail || item?.message || item?.text || item?.label || '')
          )
          .filter(Boolean)
          .join('\n');
        collectMatchesInText(errorText, needle, caseSensitive, rowIndex, row.key, 'body', matches);
        break;
      }
      default: {
        const exhaustive: never = row;
        throw new Error(`Unexpected transcript row tag: ${String(exhaustive)}`);
      }
    }
  }
  return matches;
}

/** Computes the exact `scrollTop` that vertically centers a match rect inside
 *  the visible portion of the transcript viewport (accounting for dock inset). */
export function computeCenteredMatchScrollTop({
  currentScrollTop,
  scrollHeight,
  clientHeight,
  viewportTop,
  matchTop,
  matchHeight,
  bottomInset = 0,
}: {
  currentScrollTop: number;
  scrollHeight: number;
  clientHeight: number;
  viewportTop: number;
  matchTop: number;
  matchHeight: number;
  bottomInset?: number;
}): number {
  const usableHeight = Math.max(40, clientHeight - Math.max(0, bottomInset));
  const matchOffsetInViewport = matchTop - viewportTop;
  const matchCenterInContent = currentScrollTop + matchOffsetInViewport + matchHeight / 2;
  const desired = matchCenterInContent - usableHeight / 2;
  const maxScroll = Math.max(0, scrollHeight - clientHeight);
  return Math.max(0, Math.min(maxScroll, Math.round(desired)));
}

const SEARCH_HIGHLIGHT_NAME = 'transcript-search-active';

export function clearTranscriptSearchHighlight(): void {
  const highlights = (globalThis as { CSS?: { highlights?: Map<string, unknown> } }).CSS?.highlights;
  highlights?.delete(SEARCH_HIGHLIGHT_NAME);
}

/** Finds the Nth occurrence of `query` inside `container`'s text nodes and returns a DOM Range. */
export function findOccurrenceRangeInElement(
  container: HTMLElement,
  query: string,
  occurrenceIndex: number,
  caseSensitive: boolean
): Range | null {
  const needle = query.trim();
  if (!needle) return null;
  const doc = container.ownerDocument;
  const showText = doc.defaultView?.NodeFilter?.SHOW_TEXT ?? 4;
  const walker = doc.createTreeWalker(container, showText);
  const textNodes: Text[] = [];
  let combined = '';
  const starts: number[] = [];
  let node = walker.nextNode();
  while (node) {
    const textNode = node as Text;
    const value = textNode.nodeValue ?? '';
    if (value.length > 0) {
      starts.push(combined.length);
      textNodes.push(textNode);
      combined += value;
    }
    node = walker.nextNode();
  }
  if (!combined) return null;

  const haystack = caseSensitive ? combined : combined.toLowerCase();
  const target = caseSensitive ? needle : needle.toLowerCase();
  let cursor = 0;
  let seen = 0;
  let foundAt = -1;
  while (cursor <= haystack.length - target.length) {
    const idx = haystack.indexOf(target, cursor);
    if (idx === -1) break;
    foundAt = idx;
    if (seen === occurrenceIndex) break;
    seen += 1;
    cursor = idx + Math.max(1, target.length);
  }
  if (foundAt < 0) return null;

  const endAt = foundAt + target.length;
  let startNodeIdx = 0;
  while (startNodeIdx + 1 < starts.length && (starts[startNodeIdx + 1] as number) <= foundAt) {
    startNodeIdx += 1;
  }
  let endNodeIdx = startNodeIdx;
  while (endNodeIdx + 1 < starts.length && (starts[endNodeIdx + 1] as number) < endAt) {
    endNodeIdx += 1;
  }
  const range = doc.createRange();
  const startNode = textNodes[startNodeIdx] as Text;
  const endNode = textNodes[endNodeIdx] as Text;
  range.setStart(startNode, Math.max(0, foundAt - (starts[startNodeIdx] as number)));
  range.setEnd(endNode, Math.min((endNode.nodeValue ?? '').length, endAt - (starts[endNodeIdx] as number)));
  return range;
}

/** Centers the active search match vertically inside `viewport`, including inside
 *  very long replies or newly expanded reasoning blocks. Returns true when positioned. */
export function centerSearchMatchInViewport(
  viewport: HTMLElement | null,
  match: TranscriptSearchMatch,
  query: string,
  caseSensitive: boolean
): boolean {
  if (!viewport) return false;
  const rowEl = viewport.querySelector<HTMLElement>(`.transcript-virtual-row[data-index="${match.rowIndex}"]`);
  if (!rowEl) return false;

  const scopeEl =
    match.source === 'reasoning'
      ? (rowEl.querySelector<HTMLElement>('[data-reasoning-body="true"]') ?? rowEl)
      : (rowEl.querySelector<HTMLElement>('.message-body') ?? rowEl);

  const range = findOccurrenceRangeInElement(scopeEl, query, match.occurrenceInSource, caseSensitive);
  if (range) {
    const highlights = (globalThis as { CSS?: { highlights?: Map<string, unknown> } }).CSS?.highlights;
    const HighlightCtor = (globalThis as { Highlight?: new (...ranges: Range[]) => unknown }).Highlight;
    if (highlights && HighlightCtor) {
      highlights.set(SEARCH_HIGHLIGHT_NAME, new HighlightCtor(range));
    }
  } else {
    clearTranscriptSearchHighlight();
  }

  const viewportRect = viewport.getBoundingClientRect();
  const rangeRect = range && typeof range.getBoundingClientRect === 'function' ? range.getBoundingClientRect() : null;
  const targetRect =
    rangeRect && (rangeRect.height > 0 || rangeRect.width > 0) ? rangeRect : scopeEl.getBoundingClientRect();
  const rect =
    targetRect && (targetRect.height > 0 || targetRect.width > 0) ? targetRect : rowEl.getBoundingClientRect();
  const bottomInset = Number.parseFloat(
    viewport.ownerDocument.defaultView?.getComputedStyle?.(viewport)?.getPropertyValue('--transcript-dock-inset') || '0'
  );
  const nextTop = computeCenteredMatchScrollTop({
    currentScrollTop: viewport.scrollTop,
    scrollHeight: viewport.scrollHeight,
    clientHeight: viewport.clientHeight,
    viewportTop: viewportRect.top,
    matchTop: rect.top,
    matchHeight: rect.height || 20,
    bottomInset: Number.isFinite(bottomInset) ? bottomInset : 0,
  });
  viewport.scrollTop = nextTop;
  return true;
}
