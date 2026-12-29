// Compact interactive stdin input card & "may be asking" pill shown above the
// composer when a running shell command appears to be waiting for input.
import { type FormEvent, useEffect, useRef, useState } from 'react';
import { describeShellCommand } from './command-description';
import { t } from './i18n';

export interface WaitingCommandState {
  id: string;
  command: string;
  prompt?: string;
  /** True when the waiting state is inferred heuristically ("may be asking" pill). */
  mayBeAsking?: boolean;
}

const INPUT_PROMPT_PATTERNS: readonly RegExp[] = [
  /\[(?:y\/n|n\/y|yes\/no)\]\s*:?\s*$/i,
  /\((?:y\/n|yes\/no)\)\s*:?\s*$/i,
  /(?:enter|type|input)\s+.*:\s*$/i,
  /(?:password|passphrase|token|otp|code|confirm|continue|proceed)\s*\??\s*:?\s*$/i,
  /press\s+(?:enter|return|any\s+key)/i,
  /\?\s*$/,
];

/** Heuristic check for terminal output lines that look like an interactive stdin prompt. */
export function looksLikeInputPrompt(text: string): boolean {
  const lines = String(text || '')
    .split(/\r?\n/)
    .map((line) => line.trim())
    .filter(Boolean);
  const lastLine = lines.at(-1) ?? '';
  if (!lastLine || lastLine.length > 160) return false;
  return INPUT_PROMPT_PATTERNS.some((pattern) => pattern.test(lastLine));
}

export interface WaitingCommandSource {
  id?: string;
  taskId?: string;
  command?: string;
  label?: string;
  waitingForInput?: boolean;
  mayBeAsking?: boolean;
  prompt?: string;
  lastLine?: string;
  finished?: boolean;
}

/** Extracts the first active waiting shell command from runtime job rows, if any. */
export function detectWaitingCommand(
  rows: readonly WaitingCommandSource[] | null | undefined
): WaitingCommandState | null {
  if (!Array.isArray(rows)) return null;
  for (const row of rows) {
    if (!row || row.finished) continue;
    const promptText = String(row.prompt || row.lastLine || '').trim();
    const explicit = row.waitingForInput === true || row.mayBeAsking === true;
    const heuristic = !explicit && Boolean(promptText) && looksLikeInputPrompt(promptText);
    if (!explicit && !heuristic) continue;
    const id = String(row.id || row.taskId || row.command || row.label || 'waiting-shell');
    const command = String(row.command || row.label || '').trim();
    return {
      id,
      command,
      ...(promptText ? { prompt: promptText } : {}),
      mayBeAsking: row.mayBeAsking ?? heuristic,
    };
  }
  return null;
}

export interface ComposerWaitingCommandCardProps {
  waiting: WaitingCommandState | null;
  onSendLine: (id: string, line: string) => unknown;
  onDismiss: (id: string) => void;
}

export function ComposerWaitingCommandCard({ waiting, onSendLine, onDismiss }: ComposerWaitingCommandCardProps) {
  const [line, setLine] = useState('');
  const [sending, setSending] = useState(false);
  const inputRef = useRef<HTMLInputElement | null>(null);
  const prevIdRef = useRef<string>('');
  const currentId = waiting?.id ?? '';

  useEffect(() => {
    if (prevIdRef.current === currentId) return;
    prevIdRef.current = currentId;
    setLine('');
    setSending(false);
  }, [currentId]);

  if (!waiting) return null;

  const summary = waiting.command ? describeShellCommand(waiting.command) : t('Running command');
  const submit = async (event: FormEvent) => {
    event.preventDefault();
    if (sending) return;
    setSending(true);
    try {
      await onSendLine(waiting.id, line);
      setLine('');
      inputRef.current?.focus();
    } finally {
      setSending(false);
    }
  };

  return (
    <section
      className="composer-waiting-card"
      aria-label={t('Command waiting for input')}
      data-waiting-command-id={waiting.id}
    >
      <div className="composer-waiting-head">
        <div className="composer-waiting-meta">
          <span className="composer-waiting-pill" role="status">
            {waiting.mayBeAsking !== false ? t('may be asking') : t('waiting for input')}
          </span>
          <span className="composer-waiting-summary" title={waiting.command || summary}>
            {summary}
          </span>
        </div>
        <button
          type="button"
          className="composer-waiting-dismiss"
          aria-label={t('Dismiss')}
          onClick={() => onDismiss(waiting.id)}
        >
          ✕
        </button>
      </div>
      {waiting.prompt && <pre className="composer-waiting-prompt">{waiting.prompt}</pre>}
      <form className="composer-waiting-form" onSubmit={(event) => void submit(event)}>
        <input
          ref={inputRef}
          type="text"
          className="composer-waiting-input"
          value={line}
          disabled={sending}
          aria-label={t('Reply to waiting command')}
          placeholder={t('Type input and press Enter…')}
          onChange={(event) => setLine(event.currentTarget.value)}
        />
        <button type="submit" className="composer-waiting-send" disabled={sending}>
          {t('Send')}
        </button>
      </form>
    </section>
  );
}
