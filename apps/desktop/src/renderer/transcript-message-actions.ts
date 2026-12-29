import { createContext } from 'react';
import type { TranscriptItem } from './desktop-types';
import { addReplyQuote } from './reply-quotes';
import type { TranscriptRowModel } from './transcript-rows';

/** Collects ALL visible assistant text blocks belonging to `turnKey` in
 *  transcript order, joined by blank lines. Falls back to `fallbackText` when
 *  no matching turn rows are supplied (e.g. standalone row mounts). */
export function collectTurnReplyText(
  rows: readonly TranscriptRowModel[] | undefined,
  turnKey: string,
  fallbackText: string
): string {
  if (!rows?.length || !turnKey) return fallbackText;
  const blocks: string[] = [];
  for (const row of rows) {
    if (row._tag !== 'AssistantPart' || row.turnKey !== turnKey) continue;
    if (row.item.kind !== 'assistant') continue;
    const text = String(row.item.text || '').trim();
    if (text) blocks.push(text);
  }
  return blocks.length > 0 ? blocks.join('\n\n') : fallbackText;
}

/** Collects ALL visible assistant text blocks of a turn from `(items, turnKeys)`. */
export function collectTurnReplyTextFromItems(
  items: readonly TranscriptItem[],
  turnKeys: readonly string[],
  turnKey: string,
  fallbackText: string
): string {
  if (!items.length || !turnKey) return fallbackText;
  const blocks: string[] = [];
  for (let i = 0; i < items.length; i += 1) {
    if ((turnKeys[i] || '') !== turnKey) continue;
    const item = items[i];
    if (item?.kind !== 'assistant') continue;
    const text = String(item.text || '').trim();
    if (text) blocks.push(text);
  }
  return blocks.length > 0 ? blocks.join('\n\n') : fallbackText;
}

/** Converts Markdown reply text to clean plain text while keeping fenced code
 *  bodies and paragraph spacing intact. */
export function stripMarkdownFormatting(markdown: string): string {
  const source = String(markdown || '');
  if (!source) return '';

  // Extract fenced code blocks first so inner code syntax is never altered.
  const codePlaceholders: string[] = [];
  let text = source.replace(
    /(^|\n)[ \t]*(`{3,}|~{3,})[^\n]*\n([\s\S]*?)(?:\n[ \t]*\2[`~]*[ \t]*(?=\n|$)|$)/g,
    (_match, lead: string, _fence: string, code: string) => {
      const idx = codePlaceholders.length;
      codePlaceholders.push(code.replace(/\n$/, ''));
      return `${lead}@@EASYHUB_CODE_BLOCK_${idx}@@`;
    }
  );

  // Strip HTML comments and simple tags outside code blocks.
  text = text.replace(/<!--[\s\S]*?-->/g, '');
  text = text.replace(/<br\s*\/?>/gi, '\n');

  // Images: ![alt](url) -> alt
  text = text.replace(/!\[([^\]]*)\]\([^)]*\)/g, '$1');
  // Links: [label](url) -> label
  text = text.replace(/\[([^\]]+)\]\([^)]*\)/g, '$1');
  // Reference links: [label][ref] -> label
  text = text.replace(/\[([^\]]+)\]\[[^\]]*\]/g, '$1');
  // Reference definitions: [ref]: url
  text = text.replace(/^[ \t]*\[[^\]]+\]:[ \t]*\S+.*$/gm, '');

  // Inline code: `code` -> code
  text = text.replace(/`([^`\n]+)`/g, '$1');

  // Headings: # Heading -> Heading
  text = text.replace(/^[ \t]{0,3}#{1,6}[ \t]+(.+?)[ \t]*#*$/gm, '$1');

  // Blockquote markers: > quote -> quote
  text = text.replace(/^[ \t]{0,3}(?:>[ \t]?)+/gm, '');

  // Horizontal rules
  text = text.replace(/^[ \t]{0,3}(?:[-*_][ \t]*){3,}$/gm, '');

  // Task list items & unordered/ordered list markers
  text = text.replace(/^([ \t]*)[-*+][ \t]+\[(?: |x|X)\][ \t]+/gm, '$1');
  text = text.replace(/^([ \t]*)[-*+][ \t]+/gm, '$1');
  text = text.replace(/^([ \t]*)\d+\.[ \t]+/gm, '$1');

  // Tables: strip alignment separator rows and convert pipes to tabs/spaces
  text = text.replace(/^[ \t]*\|?(?:[ \t]*:?-{3,}:?[ \t]*\|)+[ \t]*:?-{3,}:?[ \t]*\|?[ \t]*$/gm, '');
  text = text.replace(/^[ \t]*\|(.+)\|[ \t]*$/gm, (_m, row: string) =>
    row
      .split('|')
      .map((cell) => cell.trim())
      .join('  ')
  );

  // Emphasis & strikethrough
  text = text.replace(/(\*\*|__)(?=\S)([\s\S]*?\S)\1/g, '$2');
  text = text.replace(/~~(?=\S)([\s\S]*?\S)~~/g, '$1');
  text = text.replace(/(?<!\w)(\*|_)(?=\S)([^\n*]+?\S)\1(?!\w)/g, '$2');

  // Unescape Markdown backslash escapes outside code
  text = text.replace(/\\([\\`*_{}[\]()#+\-.!>~|])/g, '$1');

  // Restore fenced code block contents verbatim
  text = text.replace(/@@EASYHUB_CODE_BLOCK_(\d+)@@/g, (_m, idx: string) => codePlaceholders[Number(idx)] ?? '');

  // Collapse excessive blank lines and trailing line spaces
  return text
    .replace(/[ \t]+\n/g, '\n')
    .replace(/\n{3,}/g, '\n\n')
    .trim();
}

/** Quotes an entire reply into the conversation's composer and focuses the editor. */
export function quoteWholeReplyToComposer(sessionId: string, fullText: string): boolean {
  if (!sessionId || !fullText.trim()) return false;
  const added = addReplyQuote(sessionId, fullText);
  if (!added) return false;
  if (typeof document !== 'undefined') {
    const escaped = typeof CSS !== 'undefined' && typeof CSS.escape === 'function' ? CSS.escape(sessionId) : sessionId;
    document
      .querySelector<HTMLTextAreaElement>(`form.composer[data-composer-session-id="${escaped}"] textarea`)
      ?.focus();
  }
  return true;
}

export interface TranscriptMessageActionHooks {
  readonly readOnly?: boolean;
  /** Optional Undo hook for a turn/message (wired when backend supports turn undo). */
  readonly onUndo?: (payload: {
    sessionId: string;
    itemId: string;
    turnKey: string;
    checkpointId?: string;
  }) => void | Promise<void>;
  /** Optional Fork-from-here hook (wired when backend supports message-level fork). */
  readonly onForkFromHere?: (payload: { sessionId: string; itemId: string; turnKey: string }) => void | Promise<void>;
}

export const TranscriptMessageActionsContext = createContext<TranscriptMessageActionHooks | null>(null);

/** Resolves optional host-level Undo/Fork RPCs if exposed on `window.easyhubDesktop`. */
export function resolveHostMessageActionHooks(
  explicit: TranscriptMessageActionHooks | null
): TranscriptMessageActionHooks {
  if (explicit) return explicit;
  if (typeof window === 'undefined') return {};
  const host = (window as unknown as { easyhubDesktop?: Record<string, unknown> }).easyhubDesktop;
  const undoFn = typeof host?.undoTurn === 'function' ? (host.undoTurn as (args: unknown) => Promise<unknown>) : null;
  const forkFn =
    typeof host?.forkSessionFromMessage === 'function'
      ? (host.forkSessionFromMessage as (args: unknown) => Promise<unknown>)
      : null;
  return {
    ...(undoFn
      ? {
          onUndo: async (payload) => {
            await undoFn(payload);
          },
        }
      : {}),
    ...(forkFn
      ? {
          onForkFromHere: async (payload) => {
            await forkFn(payload);
          },
        }
      : {}),
  };
}
