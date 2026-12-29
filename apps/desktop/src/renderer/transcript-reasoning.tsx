import { ChevronRight } from 'lucide-react';
import { memo, useEffect, useId, useLayoutEffect, useRef, useState } from 'react';
import { t } from './i18n';
import { formatElapsed } from './text-format';
import { captureAnchorViewportY, restoreAnchorViewportY } from './transcript-tool/disclosure';
import type { TranscriptReasoningEntry } from './transcript-reasoning-store';

type ReasoningViewState =
  | { readonly kind: 'collapsed' }
  | { readonly kind: 'expanded'; readonly via: 'user' | 'search' };

function assertNever(value: never): never {
  throw new Error(`Unexpected reasoning state: ${String(value)}`);
}

function isReasoningExpanded(state: ReasoningViewState): boolean {
  switch (state.kind) {
    case 'collapsed':
      return false;
    case 'expanded':
      return true;
    default:
      return assertNever(state);
  }
}

export function reasoningSummaryLabel(entry: Pick<TranscriptReasoningEntry, 'durationMs' | 'streaming'>): string {
  const duration = formatElapsed(entry.durationMs);
  if (entry.streaming) {
    return duration ? t('Thinking · {{duration}}', { duration }) : t('Thinking');
  }
  if (duration) {
    return t('Thought for {{duration}}', { duration });
  }
  return t('Thought');
}

/** Renders a collapsible reasoning/thinking block with duration, viewport-Y
 *  anchor preservation on click, and automatic expansion when matched by
 *  in-conversation Ctrl+F search. */
export const TranscriptReasoningDisclosure = memo(function TranscriptReasoningDisclosure({
  reasoning,
  searchExpanded = false,
  searchQuery = '',
}: {
  reasoning: TranscriptReasoningEntry;
  /** True when the active in-conversation search match lies inside this reasoning block. */
  searchExpanded?: boolean;
  /** Current search query (used to highlight matching segments inside reasoning text). */
  searchQuery?: string;
}) {
  const [view, setView] = useState<ReasoningViewState>(() =>
    searchExpanded ? { kind: 'expanded', via: 'search' } : { kind: 'collapsed' }
  );
  const buttonRef = useRef<HTMLButtonElement | null>(null);
  const pendingAnchorRef = useRef<ReturnType<typeof captureAnchorViewportY>>(null);
  const bodyId = useId();

  useEffect(() => {
    if (searchExpanded) {
      setView((current) => (current.kind === 'expanded' ? current : { kind: 'expanded', via: 'search' }));
    }
  }, [searchExpanded]);

  const expanded = isReasoningExpanded(view);

  // biome-ignore lint/correctness/useExhaustiveDependencies: expanded triggers post-toggle anchor restoration.
  useLayoutEffect(() => {
    const anchor = pendingAnchorRef.current;
    if (!anchor) return;
    pendingAnchorRef.current = null;
    restoreAnchorViewportY(anchor);
  }, [expanded]);

  const toggle = () => {
    pendingAnchorRef.current = captureAnchorViewportY(buttonRef.current);
    setView((current) => {
      switch (current.kind) {
        case 'collapsed':
          return { kind: 'expanded', via: 'user' };
        case 'expanded':
          return { kind: 'collapsed' };
        default:
          return assertNever(current);
      }
    });
  };

  const label = reasoningSummaryLabel(reasoning);

  return (
    <section
      className="transcript-reasoning"
      data-open={expanded ? 'true' : 'false'}
      data-streaming={reasoning.streaming ? 'true' : undefined}
      data-search-expanded={view.kind === 'expanded' && view.via === 'search' ? 'true' : undefined}
      aria-label={t('Reasoning')}
    >
      <button
        ref={buttonRef}
        type="button"
        className="transcript-reasoning-toggle"
        aria-expanded={expanded}
        aria-controls={bodyId}
        onPointerDown={(event) => event.stopPropagation()}
        onClick={toggle}
      >
        <span className="transcript-reasoning-label">{label}</span>
        <span className="transcript-reasoning-chevron" aria-hidden="true">
          <ChevronRight size={14} />
        </span>
      </button>
      {expanded && (
        <div id={bodyId} className="transcript-reasoning-body" data-reasoning-body="true">
          <pre className="transcript-reasoning-text" data-scrollable>
            {renderHighlightedReasoning(reasoning.text, searchQuery)}
          </pre>
        </div>
      )}
    </section>
  );
});

function renderHighlightedReasoning(text: string, query: string): React.ReactNode {
  const needle = query.trim();
  if (!needle) return text;
  const lowerText = text.toLowerCase();
  const lowerNeedle = needle.toLowerCase();
  const parts: React.ReactNode[] = [];
  let cursor = 0;
  let matchIndex = lowerText.indexOf(lowerNeedle, cursor);
  let key = 0;
  while (matchIndex !== -1) {
    if (matchIndex > cursor) parts.push(text.slice(cursor, matchIndex));
    parts.push(
      <mark key={`rm-${key++}`} className="transcript-search-highlight" data-reasoning-match="true">
        {text.slice(matchIndex, matchIndex + needle.length)}
      </mark>
    );
    cursor = matchIndex + needle.length;
    matchIndex = lowerText.indexOf(lowerNeedle, cursor);
  }
  if (parts.length === 0) return text;
  if (cursor < text.length) parts.push(text.slice(cursor));
  return parts;
}
