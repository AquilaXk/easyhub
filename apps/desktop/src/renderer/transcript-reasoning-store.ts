import type { TranscriptItem } from './desktop-types';
import { asRecord, publicThinkingSummary } from './text-format';

export interface TranscriptReasoningEntry {
  readonly text: string;
  readonly durationMs: number;
  readonly streaming: boolean;
}

const MAX_REASONING_ENTRIES = 512;
const STORAGE_PREFIX = 'easyhub.desktop.reasoning.v1:';
const memoryCache = new Map<string, TranscriptReasoningEntry>();

function compositeKey(sessionId: string, scopeKey: string): string {
  return `${sessionId || 'default'}\0${scopeKey}`;
}

function readSessionStorage(key: string): TranscriptReasoningEntry | null {
  try {
    if (typeof window === 'undefined' || !window.sessionStorage) return null;
    const raw = window.sessionStorage.getItem(`${STORAGE_PREFIX}${key}`);
    if (!raw) return null;
    const parsed = JSON.parse(raw) as Record<string, unknown>;
    const text = typeof parsed.text === 'string' ? parsed.text.trim() : '';
    if (!text) return null;
    const durationMs = Math.max(0, Number(parsed.durationMs) || 0);
    return { text, durationMs, streaming: false };
  } catch {
    return null;
  }
}

function writeSessionStorage(key: string, entry: TranscriptReasoningEntry): void {
  try {
    if (typeof window === 'undefined' || !window.sessionStorage) return;
    window.sessionStorage.setItem(
      `${STORAGE_PREFIX}${key}`,
      JSON.stringify({ text: entry.text, durationMs: entry.durationMs })
    );
  } catch {
    // Quota or storage-less environments fall back cleanly to in-memory cache.
  }
}

function readDurationMs(source: Record<string, unknown> | null): number {
  if (!source) return 0;
  for (const field of ['reasoningDurationMs', 'thinkingMs', 'thinkingAccumulatedMs', 'durationMs', 'elapsedMs']) {
    const value = Number(source[field]);
    if (Number.isFinite(value) && value > 0) return value;
  }
  const startedAt = Number(source.thinkingStartedAt ?? source.reasoningStartedAt ?? source.startedAt);
  const completedAt = Number(source.thinkingCompletedAt ?? source.reasoningCompletedAt ?? source.completedAt);
  if (Number.isFinite(startedAt) && Number.isFinite(completedAt) && completedAt > startedAt) {
    return completedAt - startedAt;
  }
  return 0;
}

function readReasoningTextFromValue(value: unknown): { text: string; durationMs: number } {
  if (typeof value === 'string') {
    return { text: value.trim(), durationMs: 0 };
  }
  const record = asRecord(value);
  if (!record) return { text: '', durationMs: 0 };
  const summary = publicThinkingSummary(record);
  const direct =
    summary ||
    (typeof record.text === 'string' ? record.text.trim() : '') ||
    (typeof record.content === 'string' ? record.content.trim() : '') ||
    (typeof record.summary === 'string' ? record.summary.trim() : '') ||
    (typeof record.reasoning === 'string' ? record.reasoning.trim() : '') ||
    (typeof record.thinking === 'string' ? record.thinking.trim() : '');
  return { text: direct, durationMs: readDurationMs(record) };
}

/** Extracts reasoning/thought content and duration from a transcript item and optional completion record. */
export function extractItemReasoning(
  item: TranscriptItem | undefined,
  completion?: TranscriptItem
): TranscriptReasoningEntry | null {
  if (!item) return null;
  const record = asRecord(item);
  if (!record) return null;

  let text = '';
  let durationMs = 0;

  for (const field of [
    'reasoning',
    'reasoningText',
    'thinking',
    'thoughts',
    'reasoningSummary',
    'thinkingSummary',
    'publicSummary',
    'publicReasoningSummary',
  ]) {
    if (!(field in record) || record[field] == null) continue;
    const extracted = readReasoningTextFromValue(record[field]);
    if (extracted.text) {
      text = extracted.text;
      if (extracted.durationMs > durationMs) durationMs = extracted.durationMs;
      break;
    }
  }

  if (!text) return null;

  if (durationMs <= 0) {
    durationMs = readDurationMs(record);
  }
  if (durationMs <= 0 && completion) {
    durationMs = readDurationMs(asRecord(completion));
  }

  return {
    text,
    durationMs: Math.max(0, durationMs),
    streaming: Boolean(item.streaming),
  };
}

/** Persists reasoning text across stops, failures, retries, and reloads (bounded LRU + sessionStorage). */
export function rememberTurnReasoning(
  sessionId: string,
  scopeKey: string,
  entry: { text: string; durationMs?: number; streaming?: boolean }
): void {
  const text = String(entry.text || '').trim();
  if (!scopeKey || !text) return;
  const key = compositeKey(sessionId, scopeKey);
  const previous = memoryCache.get(key);
  const durationMs = Math.max(0, Number(entry.durationMs) || 0, previous?.durationMs ?? 0);
  const next: TranscriptReasoningEntry = {
    text: text.length >= (previous?.text.length ?? 0) ? text : (previous?.text ?? text),
    durationMs,
    streaming: Boolean(entry.streaming),
  };
  memoryCache.delete(key);
  memoryCache.set(key, next);
  while (memoryCache.size > MAX_REASONING_ENTRIES) {
    const oldest = memoryCache.keys().next().value;
    if (typeof oldest !== 'string') break;
    memoryCache.delete(oldest);
  }
  writeSessionStorage(key, next);
}

/** Reads persisted reasoning for a specific row or turn (survives reloads via sessionStorage). */
export function readTurnReasoning(sessionId: string, scopeKey: string): TranscriptReasoningEntry | null {
  if (!scopeKey) return null;
  const key = compositeKey(sessionId, scopeKey);
  const cached = memoryCache.get(key);
  if (cached) return cached;
  const stored = readSessionStorage(key);
  if (stored) {
    memoryCache.set(key, stored);
    return stored;
  }
  return null;
}

/** Resolves reasoning for a transcript row: direct item fields take priority and refresh
 *  the persisted cache under `rowKey`; if absent (e.g. after stop/failure/retry/reload),
 *  falls back to persisted reasoning for `rowKey`, and when `allowTurnFallback` is true
 *  (e.g. failed/stopped turn rows or turns whose live reasoning was captured before settlement),
 *  falls back to `turn:<turnKey>`. */
export function resolveRowReasoning(
  sessionId: string,
  item: TranscriptItem | undefined,
  options: {
    completion?: TranscriptItem;
    rowKey?: string;
    turnKey?: string;
    allowTurnFallback?: boolean;
  } = {}
): TranscriptReasoningEntry | null {
  const direct = extractItemReasoning(item, options.completion);
  if (direct) {
    if (options.rowKey) rememberTurnReasoning(sessionId, options.rowKey, direct);
    return direct;
  }
  if (options.rowKey) {
    const byRow = readTurnReasoning(sessionId, options.rowKey);
    if (byRow) return byRow;
  }
  if (options.allowTurnFallback && options.turnKey) {
    const byTurn = readTurnReasoning(sessionId, `turn:${options.turnKey}`);
    if (byTurn) return byTurn;
  }
  return null;
}

export function clearSessionReasoning(sessionId?: string): void {
  if (!sessionId) {
    memoryCache.clear();
    try {
      if (typeof window !== 'undefined' && window.sessionStorage) {
        const keys: string[] = [];
        for (let i = 0; i < window.sessionStorage.length; i += 1) {
          const k = window.sessionStorage.key(i);
          if (k?.startsWith(STORAGE_PREFIX)) keys.push(k);
        }
        for (const k of keys) window.sessionStorage.removeItem(k);
      }
    } catch {
      // Ignore storage access errors.
    }
    return;
  }
  const prefix = `${sessionId}\0`;
  for (const key of [...memoryCache.keys()]) {
    if (key.startsWith(prefix)) memoryCache.delete(key);
  }
  try {
    if (typeof window !== 'undefined' && window.sessionStorage) {
      const fullPrefix = `${STORAGE_PREFIX}${prefix}`;
      const keys: string[] = [];
      for (let i = 0; i < window.sessionStorage.length; i += 1) {
        const k = window.sessionStorage.key(i);
        if (k?.startsWith(fullPrefix)) keys.push(k);
      }
      for (const k of keys) window.sessionStorage.removeItem(k);
    }
  } catch {
    // Ignore storage access errors.
  }
}
