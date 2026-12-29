import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type CSSProperties,
  type KeyboardEvent as ReactKeyboardEvent,
  type RefObject,
} from 'react';
import { t } from './i18n';
import { readerRows } from './transcript-list-reader-place';
import type { TranscriptRowModel } from './transcript-rows';
import {
  activeOutlineTickIndex,
  adjacentPromptRowIndex,
  buildConversationOutline,
  isPromptRailNavigationShortcut,
  type OutlineTick,
} from './conversation-outline-model';
import { useConversationOutlineEnabled } from './conversation-outline-preference';

type OutlinePopoverState =
  | { readonly kind: 'closed' }
  | { readonly kind: 'preview'; readonly tickIndex: number; readonly via: 'pointer' | 'focus' };

function assertNever(value: never): never {
  throw new Error(`Unexpected variant: ${String(value)}`);
}

function previewTickOf(state: OutlinePopoverState, ticks: readonly OutlineTick[]): OutlineTick | null {
  switch (state.kind) {
    case 'closed':
      return null;
    case 'preview':
      return ticks[state.tickIndex] ?? null;
    default:
      return assertNever(state);
  }
}

/** 24-tick conversation minimap rail docked along the right edge of long transcripts.
 *  Auto-hides on short conversations (< 4 turns) and tracks viewport progress via passive
 *  scroll + rAF (no IntersectionObserver, keeping Chromium compositor frames quiet). */
export function ConversationOutline({
  rows,
  viewport,
  onJumpToRow,
  revealed = true,
  enabled: enabledProp,
}: {
  rows: readonly TranscriptRowModel[];
  viewport: RefObject<HTMLDivElement | null>;
  onJumpToRow: (rowIndex: number) => void;
  revealed?: boolean;
  /** Optional override for the persisted user toggle preference. */
  enabled?: boolean;
}) {
  const prefEnabled = useConversationOutlineEnabled();
  const railVisible = enabledProp ?? prefEnabled;
  const ticks = useMemo(() => buildConversationOutline(rows), [rows]);
  const [activeIndex, setActiveIndex] = useState(0);
  const [popover, setPopover] = useState<OutlinePopoverState>({ kind: 'closed' });
  const buttonRefs = useRef<Array<HTMLButtonElement | null>>([]);
  const ticksRef = useRef(ticks);
  ticksRef.current = ticks;
  const rowsRef = useRef(rows);
  rowsRef.current = rows;
  const rowCountRef = useRef(rows.length);
  rowCountRef.current = rows.length;
  const lastNavigatedRowRef = useRef<number | null>(null);

  // Keep activeIndex in range whenever the tick list shrinks or resets.
  useEffect(() => {
    if (ticks.length === 0) {
      setPopover({ kind: 'closed' });
      return;
    }
    setActiveIndex((current) => Math.min(ticks.length - 1, Math.max(0, current)));
  }, [ticks.length]);

  useEffect(() => {
    const element = viewport.current;
    if (!element || ticks.length === 0 || !revealed) return undefined;
    let frame = 0;
    const syncActive = () => {
      frame = 0;
      lastNavigatedRowRef.current = null;
      const currentTicks = ticksRef.current;
      if (currentTicks.length === 0) return;
      const range = readerRows(element);
      if (range) {
        const next = activeOutlineTickIndex(currentTicks, range.from);
        if (next >= 0) setActiveIndex(next);
        return;
      }
      const maxScroll = Math.max(0, element.scrollHeight - element.clientHeight);
      if (maxScroll <= 0) {
        setActiveIndex(currentTicks.length - 1);
        return;
      }
      const ratio = Math.min(1, Math.max(0, element.scrollTop / maxScroll));
      const approxRow = Math.round(ratio * Math.max(0, rowCountRef.current - 1));
      const next = activeOutlineTickIndex(currentTicks, approxRow);
      if (next >= 0) setActiveIndex(next);
    };
    const schedule = () => {
      if (frame) return;
      frame = window.requestAnimationFrame(syncActive);
    };
    syncActive();
    element.addEventListener('scroll', schedule, { passive: true });
    return () => {
      element.removeEventListener('scroll', schedule);
      if (frame) window.cancelAnimationFrame(frame);
    };
  }, [revealed, ticks, viewport]);

  const jumpToTick = useCallback(
    (tick: OutlineTick) => {
      lastNavigatedRowRef.current = tick.rowIndex;
      setActiveIndex(tick.tickIndex);
      onJumpToRow(tick.rowIndex);
    },
    [onJumpToRow]
  );

  // Prompt-to-prompt keyboard navigation (Alt+Up/Down; Cmd+Option+Up/Down on macOS).
  useEffect(() => {
    if (!revealed) return undefined;
    const viewportEl = viewport.current;
    const scopeEl = viewportEl?.closest<HTMLElement>('.conversation') ?? viewportEl;
    if (!scopeEl) return undefined;
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.defaultPrevented || event.isComposing) return;
      const direction = isPromptRailNavigationShortcut(event);
      if (!direction) return;
      const currentRows = rowsRef.current;
      if (currentRows.length === 0) return;
      const element = viewport.current;
      let currentRow = lastNavigatedRowRef.current;
      if (currentRow === null && element) {
        const range = readerRows(element);
        if (range) {
          currentRow = range.from;
        } else {
          const maxScroll = Math.max(0, element.scrollHeight - element.clientHeight);
          const ratio = maxScroll > 0 ? Math.min(1, Math.max(0, element.scrollTop / maxScroll)) : 1;
          currentRow = Math.round(ratio * Math.max(0, currentRows.length - 1));
        }
      }
      const nextRow = adjacentPromptRowIndex(currentRows, currentRow ?? 0, direction);
      if (nextRow < 0) return;
      event.preventDefault();
      event.stopPropagation();
      lastNavigatedRowRef.current = nextRow;
      const nextTick = activeOutlineTickIndex(ticksRef.current, nextRow);
      if (nextTick >= 0) setActiveIndex(nextTick);
      onJumpToRow(nextRow);
    };
    scopeEl.addEventListener('keydown', onKeyDown, true);
    return () => scopeEl.removeEventListener('keydown', onKeyDown, true);
  }, [onJumpToRow, revealed, viewport]);

  const handleTickKeyDown = useCallback((event: ReactKeyboardEvent<HTMLButtonElement>, index: number) => {
    const last = ticksRef.current.length - 1;
    if (last < 0) return;
    let targetIndex: number | null = null;
    if (event.key === 'ArrowDown') targetIndex = Math.min(last, index + 1);
    else if (event.key === 'ArrowUp') targetIndex = Math.max(0, index - 1);
    else if (event.key === 'Home') targetIndex = 0;
    else if (event.key === 'End') targetIndex = last;
    else if (event.key === 'Escape') {
      event.preventDefault();
      setPopover({ kind: 'closed' });
      return;
    }
    if (targetIndex === null || targetIndex === index) return;
    event.preventDefault();
    buttonRefs.current[targetIndex]?.focus();
    setPopover({ kind: 'preview', tickIndex: targetIndex, via: 'focus' });
  }, []);

  if (!revealed || !railVisible || ticks.length === 0) return null;

  const previewTick = previewTickOf(popover, ticks);
  const popoverOffsetPercent =
    previewTick && ticks.length > 1 ? (previewTick.tickIndex / (ticks.length - 1)) * 100 : 50;

  return (
    <nav
      className="conversation-outline"
      aria-label={t('Conversation outline')}
      data-tick-count={ticks.length}
      onMouseLeave={() =>
        setPopover((current) =>
          current.kind === 'preview' && current.via === 'pointer' ? { kind: 'closed' } : current
        )
      }
    >
      {previewTick && (
        <div
          className="conversation-outline-popover"
          role="status"
          aria-live="polite"
          style={{ top: `${popoverOffsetPercent}%` }}
        >
          <span className="conversation-outline-popover-meta">
            {t('Turn {{number}} of {{total}}', {
              number: previewTick.turnNumber,
              total: previewTick.totalTurns,
            })}
          </span>
          <span className="conversation-outline-popover-text">{previewTick.preview}</span>
        </div>
      )}
      <ul className="conversation-outline-track">
        {ticks.map((tick) => {
          const active = tick.tickIndex === activeIndex;
          const previewed = popover.kind === 'preview' && popover.tickIndex === tick.tickIndex;
          return (
            <li key={tick.id} className="conversation-outline-item">
              <button
                ref={(node) => {
                  buttonRefs.current[tick.tickIndex] = node;
                }}
                type="button"
                className="conversation-outline-tick"
                tabIndex={active ? 0 : -1}
                aria-current={active ? 'location' : undefined}
                aria-label={t('Jump to turn {{number}}: {{preview}}', {
                  number: tick.turnNumber,
                  preview: tick.preview,
                })}
                data-active={active ? 'true' : undefined}
                data-previewed={previewed ? 'true' : undefined}
                data-archived={tick.archived ? 'true' : undefined}
                data-turn={tick.turnNumber}
                onClick={() => jumpToTick(tick)}
                onMouseEnter={() => setPopover({ kind: 'preview', tickIndex: tick.tickIndex, via: 'pointer' })}
                onFocus={() => setPopover({ kind: 'preview', tickIndex: tick.tickIndex, via: 'focus' })}
                onBlur={(event) => {
                  if (
                    !event.currentTarget.closest('.conversation-outline')?.contains(event.relatedTarget as Node | null)
                  ) {
                    setPopover({ kind: 'closed' });
                  }
                }}
                onKeyDown={(event) => handleTickKeyDown(event, tick.tickIndex)}
              >
                <span
                  className="conversation-outline-bar"
                  aria-hidden="true"
                  style={{ '--outline-bar-scale': String(tick.barScale) } as CSSProperties}
                />
              </button>
            </li>
          );
        })}
      </ul>
    </nav>
  );
}
