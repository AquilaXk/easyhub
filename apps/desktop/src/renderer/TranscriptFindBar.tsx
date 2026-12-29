import { CaseSensitive, ChevronDown, ChevronUp, Search, X } from 'lucide-react';
import { type KeyboardEvent as ReactKeyboardEvent, type RefObject, useEffect, useRef } from 'react';
import { t } from './i18n';

export function TranscriptFindBar({
  open,
  query,
  caseSensitive,
  activeIndex,
  totalMatches,
  onQueryChange,
  onToggleCase,
  onNext,
  onPrev,
  onClose,
  inputRef,
}: {
  open: boolean;
  query: string;
  caseSensitive: boolean;
  activeIndex: number;
  totalMatches: number;
  onQueryChange: (query: string) => void;
  onToggleCase: () => void;
  onNext: () => void;
  onPrev: () => void;
  onClose: () => void;
  inputRef?: RefObject<HTMLInputElement | null>;
}) {
  const internalRef = useRef<HTMLInputElement | null>(null);
  const fieldRef = inputRef ?? internalRef;

  useEffect(() => {
    if (!open) return;
    const input = fieldRef.current;
    if (!input) return;
    input.focus({ preventScroll: true });
    input.select();
  }, [open, fieldRef]);

  if (!open) return null;

  const currentDisplay = totalMatches > 0 ? activeIndex + 1 : 0;
  const counterText = `${currentDisplay} / ${totalMatches}`;
  const hasQuery = query.trim().length > 0;

  const handleKeyDown = (event: ReactKeyboardEvent<HTMLInputElement>) => {
    if (event.key === 'Escape') {
      event.preventDefault();
      event.stopPropagation();
      onClose();
      return;
    }
    if (event.key === 'Enter') {
      event.preventDefault();
      event.stopPropagation();
      if (event.shiftKey) onPrev();
      else onNext();
    }
  };

  return (
    <search
      className="transcript-find-bar"
      aria-label={t('Find in conversation')}
      data-has-query={hasQuery ? 'true' : undefined}
      data-no-matches={hasQuery && totalMatches === 0 ? 'true' : undefined}
    >
      <span className="transcript-find-icon" aria-hidden="true">
        <Search size={14} />
      </span>
      <input
        ref={fieldRef}
        type="search"
        className="transcript-find-input"
        value={query}
        placeholder={t('Find in conversation')}
        aria-label={t('Find in conversation')}
        spellCheck={false}
        onChange={(event) => onQueryChange(event.target.value)}
        onKeyDown={handleKeyDown}
      />
      <span className="transcript-find-count" role="status" aria-live="polite" aria-atomic="true">
        {counterText}
      </span>
      <button
        type="button"
        className="transcript-find-button transcript-find-case"
        aria-label={t('Match case')}
        aria-pressed={caseSensitive}
        data-active={caseSensitive ? 'true' : undefined}
        title={t('Match case')}
        onClick={onToggleCase}
      >
        <CaseSensitive size={15} aria-hidden="true" />
      </button>
      <button
        type="button"
        className="transcript-find-button"
        aria-label={t('Previous match')}
        title={t('Previous match')}
        disabled={totalMatches === 0}
        onClick={onPrev}
      >
        <ChevronUp size={15} aria-hidden="true" />
      </button>
      <button
        type="button"
        className="transcript-find-button"
        aria-label={t('Next match')}
        title={t('Next match')}
        disabled={totalMatches === 0}
        onClick={onNext}
      >
        <ChevronDown size={15} aria-hidden="true" />
      </button>
      <button
        type="button"
        className="transcript-find-button"
        aria-label={t('Close search')}
        title={t('Close search')}
        onClick={onClose}
      >
        <X size={15} aria-hidden="true" />
      </button>
    </search>
  );
}
