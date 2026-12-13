import { ChevronRight } from 'lucide-react';
import React, { lazy, type ReactNode, Suspense, useLayoutEffect, useRef, useState } from 'react';
// biome-ignore format: @ts-expect-error must precede the specifier
// @ts-expect-error The shared runtime module is plain ESM and has no declaration file.
import { splitLineDeltaTokens } from '../../../../../packages/protocol-client/src/rows/tool-card-model.mjs';
import { t } from '../i18n';
import { LocalPathMention } from '../MarkdownLink';
import { preloadMarkdownBody } from '../markdown-body-loader';
import { StreamingMarkdownFallbackContext } from '../StreamingMarkdownBody';
import { CodeDiff } from '../transcript-diff';
import { CopyControl } from '../transcript-primitives';
import { diffTargetPath, shortMachineId, TOOL_DETAIL_LABELS, toolActivityIsCompleted } from '../transcript-tool-model';
import {
  ToolCode,
  ToolCommand,
  ToolFileList,
  ToolPanel,
  ToolSections,
  toolCodeRowsPlain,
} from '../transcript-tool-panel';
import {
  capPresentation,
  previewOutputLines,
  type ToolActivityPresentation,
  type ToolActivityPreviewMode,
  toolActivityLooksMarkdown,
} from '../transcript-tool-preview';
import { ToolDiffCounts, ToolWorkingStatus } from './browser-card';

export interface DetailLinePart {
  text: string;
  delta?: '+' | '-';
}

const LazyToolMarkdownBody = lazy(preloadMarkdownBody);
let loadedToolMarkdownBody: Awaited<ReturnType<typeof preloadMarkdownBody>>['default'] | null = null;
let toolMarkdownWarm: Promise<void> | null = null;

/** Loads the rich renderer once, when a transcript starts, and keeps the
 *  component: a body mounted afterwards draws rendered at once instead of
 *  showing its raw text for the first time and swapping. */
export function warmToolMarkdownBody(): Promise<void> {
  toolMarkdownWarm ||= preloadMarkdownBody().then(
    (module) => {
      loadedToolMarkdownBody = module.default;
    },
    () => {
      toolMarkdownWarm = null;
    }
  );
  return toolMarkdownWarm;
}

function ToolMarkdownBody(props: React.ComponentProps<typeof LazyToolMarkdownBody>) {
  const Loaded = loadedToolMarkdownBody;
  return Loaded ? <Loaded {...props} /> : <LazyToolMarkdownBody {...props} />;
}

function structuredKindLabel(kind: string): string {
  if (kind === 'questions') return TOOL_DETAIL_LABELS.questions;
  return kind === 'todos' ? TOOL_DETAIL_LABELS.todos : TOOL_DETAIL_LABELS.plan;
}

export function ToolActivityRichBody({ text, fallbackClassName }: { text: string; fallbackClassName: string }) {
  const fallback = <pre className={fallbackClassName}>{text}</pre>;
  return (
    <div className="markdown tool-activity-markdown">
      <StreamingMarkdownFallbackContext.Provider value={fallback}>
        <Suspense fallback={fallback}>
          <ToolMarkdownBody text={text} copyControl={CopyControl} />
        </Suspense>
      </StreamingMarkdownFallbackContext.Provider>
    </div>
  );
}

function ToolActivityBody({ text, className }: { text: string; className: string }) {
  if (!toolActivityLooksMarkdown(text)) return <pre className={className}>{text}</pre>;
  return <ToolActivityRichBody text={text} fallbackClassName={className} />;
}

/** The closed row already carries this outcome as +/- chips. */
function rowShowsOutcome(presentation: ToolActivityPresentation): boolean {
  return (splitLineDeltaTokens(presentation.resultLabel) as DetailLinePart[]).some((part) => part.delta);
}

export function toolActivityMetaLine(presentation: ToolActivityPresentation): string {
  const verb = presentation.verb.trim().toLocaleLowerCase();
  // The row already opens with its verb: a part that only repeats it ("Run ·
  // Running") adds nothing.
  const repeatsVerb = (part: string) => {
    const text = part.toLocaleLowerCase();
    return Boolean(verb) && (text === verb || text.startsWith(`${verb} `));
  };
  // A non-neutral outcome carries the meta's status and id itself
  // (toolActivityOutcomeText); the meta line keeps only what is left.
  const outcomeShown = presentation.tone !== 'neutral' && Boolean(presentation.resultLabel);
  const parts = [
    ...(outcomeShown ? [] : presentation.metaText.split(' · ').filter((part) => !repeatsVerb(part))),
    presentation.tone === 'neutral' && !rowShowsOutcome(presentation) ? presentation.resultLabel : '',
    ...(presentation.fieldsInline ? presentation.fields.map((field) => `${field.label} ${field.value}`) : []),
  ]
    .filter(Boolean)
    .map(shortMachineId);
  // The subject already says what a part repeats ("대기 · 971b88" + "971b88").
  const subject = shortMachineId(presentation.subject).toLocaleLowerCase();
  const inSubject = new Set([subject, ...subject.split(' · ')]);
  return [...new Set(parts)].filter((part) => !inSubject.has(part.toLocaleLowerCase())).join(' · ');
}

/** A failed row reads outcome first, then the id: "실패 · 종료 1 · 711cd8". */
export function toolActivityOutcomeText(presentation: ToolActivityPresentation): string {
  const outcome = shortMachineId(presentation.resultLabel);
  const verb = presentation.verb.trim().toLocaleLowerCase();
  const subject = shortMachineId(presentation.subject).toLocaleLowerCase();
  const skip = new Set([verb, subject, ...subject.split(' · '), ...outcome.toLocaleLowerCase().split(' · ')]);
  const rest = presentation.metaText
    .split(' · ')
    .map(shortMachineId)
    .filter((part) => part && !skip.has(part.toLocaleLowerCase()));
  return [...new Set([outcome, ...rest])].join(' · ');
}

export function ToolRowOutcome({
  presentation,
  metaBesideVerb = !presentation.hasDetails,
}: {
  presentation: ToolActivityPresentation;
  metaBesideVerb?: boolean;
}) {
  // A row that cannot open, or names no subject, has nowhere else to keep its
  // status and id: they ride here, beside the verb ("실행 · 완료 · 971b88").
  if (metaBesideVerb && presentation.tone === 'neutral' && presentation.metaText) {
    const meta = toolActivityMetaLine({ ...presentation, resultLabel: '', fields: [], fieldsInline: false });
    if (meta) return <span className="tool-activity-item-result">{meta}</span>;
  }
  if (!presentation.resultLabel) return null;
  // A file change says its lines once, in the pill beside its name.
  if (presentation.diffCounts && presentation.tone === 'neutral') return null;
  // A failed command's row stays one short line: its red verb already says it
  // failed, so the row adds only the exit ("종료 코드 2"); the error itself
  // (often a long interpreter path) is in the output below.
  if (presentation.command && presentation.tone === 'error') {
    return <span className="tool-activity-item-result">{presentation.outputNote || t('Failed')}</span>;
  }
  if (presentation.tone !== 'neutral') {
    const text = toolActivityOutcomeText(presentation);
    const reason = presentation.outcomeReason;
    const at = reason ? text.indexOf(reason) : -1;
    // The status, exit and id stay whole; only the reason gives way.
    if (at < 0) return <span className="tool-activity-item-result">{text}</span>;
    return (
      <span className="tool-activity-item-result" data-reason="true">
        <span className="tool-activity-item-chips">{text.slice(0, at)}</span>
        <span className="tool-activity-item-reason">{reason}</span>
        <span className="tool-activity-item-chips">{text.slice(at + reason.length)}</span>
      </span>
    );
  }
  const deltas = (splitLineDeltaTokens(presentation.resultLabel) as DetailLinePart[]).filter((part) => part.delta);
  if (!deltas.length) return null;
  return (
    <span className="tool-activity-item-result">
      {deltas.map((part, index) => (
        // biome-ignore lint/suspicious/noArrayIndexKey: tokens of one label string; the position is the identity.
        <em key={index} data-delta={part.delta}>
          {part.text}
        </em>
      ))}
    </span>
  );
}

/** A call a server window lost the result of with its link: it says so
 *  instead of running forever, and is never run again. Unknown is not failed:
 *  the row takes the warning tone. */
export function outcomeUnknownPresentation(base: ToolActivityPresentation): ToolActivityPresentation {
  return { ...base, pending: false, tone: 'warning', resultLabel: t('Outcome unknown'), outcomeReason: '' };
}

export function renderToolActivityHeader({
  presentation,
  open,
  onToggle,
  contentId,
  startedAt,
}: {
  presentation: ToolActivityPresentation;
  open: boolean;
  onToggle: () => void;
  contentId: string;
  startedAt: number;
}) {
  // The row is a plain container: the disclosure is a stretched sibling
  // button and the file link a separate button, so controls never nest.
  // Clicks on the row's text reach the container and toggle like before.
  const metaLine = presentation.hasDetails ? toolActivityMetaLine(presentation) : '';
  return (
    // biome-ignore lint/a11y/noStaticElementInteractions: the stretched sibling button is the keyboard path; this click only widens the target.
    <div
      className="tool-header tool-activity-item-header"
      title={[presentation.title, presentation.subject, presentation.resultLabel, metaLine].filter(Boolean).join(' · ')}
      data-disclosure={presentation.hasDetails ? 'true' : 'false'}
      onPointerDown={(event) => event.stopPropagation()}
      onClick={presentation.hasDetails ? onToggle : undefined}
      onKeyDown={
        presentation.hasDetails
          ? (event) => {
              if (event.target === event.currentTarget && (event.key === 'Enter' || event.key === ' ')) {
                event.preventDefault();
                onToggle();
              }
            }
          : undefined
      }
    >
      {presentation.hasDetails && (
        <button
          type="button"
          className="tool-activity-item-toggle"
          aria-label={[presentation.verb, presentation.headerSubject].filter(Boolean).join(' ')}
          aria-expanded={open}
          aria-controls={contentId}
          onClick={(event) => {
            event.stopPropagation();
            onToggle();
          }}
        />
      )}
      <span className="tool-title tool-activity-item-title">
        <b>{presentation.verb}</b>
        {presentation.headerSubject && (
          <small data-kind={presentation.subjectKind}>
            {presentation.subjectIsTarget ? (
              <LocalPathMention path={presentation.targetPath} line={presentation.targetLine}>
                {presentation.headerSubject}
              </LocalPathMention>
            ) : (
              presentation.headerSubject
            )}
          </small>
        )}
      </span>
      <ToolDiffCounts counts={presentation.diffCounts} />
      <ToolRowOutcome
        presentation={presentation}
        metaBesideVerb={!presentation.hasDetails || !presentation.headerSubject}
      />
      {presentation.pending && <ToolWorkingStatus startedAt={startedAt} />}
      {presentation.pending && (
        <span className="sr-only" role="status">
          {t('Running')}
        </span>
      )}
      {presentation.hasDetails && (
        <span className="tool-chevron" aria-hidden="true">
          <ChevronRight size={16} />
        </span>
      )}
    </div>
  );
}

// Every box a preview may cut short: plates and plain output. A command is
// always shown whole.
const PREVIEW_CUT_SELECTOR = '.tool-panel:not([data-kind="command"]) > .tool-panel-body, .tool-activity-item-output';

/** A command run: the command sits in its own framed box, highlighted as
 *  shell, and what it printed follows as plain terminal text below the box. */
function renderToolActivityTerminal(
  presentation: ToolActivityPresentation,
  outputText = presentation.outputText,
  full = presentation
) {
  return (
    <section className="tool-activity-item-section tool-activity-terminal">
      <ToolPanel kind="command" copyValue={[full.command, full.outputText].filter(Boolean).join('\n\n')}>
        <span className="tool-terminal-prompt" aria-hidden="true">
          $
        </span>
        <ToolCommand command={presentation.command} />
      </ToolPanel>
      {outputText && (
        <pre className="tool-activity-item-output tool-terminal-output" data-scrollable>
          {outputText}
        </pre>
      )}
    </section>
  );
}

function renderToolActivityStructured(presentation: ToolActivityPresentation) {
  return (
    <section className="tool-activity-item-section">
      <span>{structuredKindLabel(presentation.structuredKind)}</span>
      <div className="tool-activity-structured-list">
        {presentation.structuredRows.map((row, index) => (
          // biome-ignore lint/suspicious/noArrayIndexKey: row text can repeat; the position within the list is the identity.
          <div className="tool-activity-structured-row" data-status={row.status} key={`${row.text}:${index}`}>
            <span className="tool-activity-structured-marker" aria-hidden="true">
              {toolActivityIsCompleted(row.status) ? '✓' : '○'}
            </span>
            {presentation.structuredKind === 'questions' ? (
              <span className="tool-activity-structured-question">
                <span className="tool-activity-structured-content">{row.text}</span>
                {row.answer && (
                  <span className="tool-activity-structured-answer">
                    <span>{TOOL_DETAIL_LABELS.answer}</span>
                    {row.answer}
                  </span>
                )}
              </span>
            ) : (
              <span className="tool-activity-structured-content">{row.text}</span>
            )}
          </div>
        ))}
      </div>
    </section>
  );
}

function renderToolActivityReplacement(presentation: ToolActivityPresentation, full = presentation) {
  const sides = [
    { kind: 'before', label: TOOL_DETAIL_LABELS.before, text: presentation.beforeText, copy: full.beforeText },
    { kind: 'after', label: TOOL_DETAIL_LABELS.after, text: presentation.afterText, copy: full.afterText },
  ];
  return (
    <section className="tool-activity-item-section tool-activity-replacement">
      {sides.map((side) => (
        <ToolPanel
          className="tool-activity-replacement-block"
          kind={side.kind}
          label={side.label}
          copyValue={side.copy}
          key={side.kind}
        >
          <ToolCode rows={toolCodeRowsPlain(side.text)} language={presentation.replacementLanguage} />
        </ToolPanel>
      ))}
    </section>
  );
}

/** A tool's own result: file rows, JSON, a rendered answer, or plain text. */
function renderToolActivityOutput(
  presentation: ToolActivityPresentation,
  outputText: string,
  full: ToolActivityPresentation,
  richOutput: boolean
) {
  const className = 'tool-activity-item-section tool-activity-item-result-block';
  if (presentation.entries.length > 0) {
    return (
      <ToolPanel className={className} kind="files" copyValue={full.outputText}>
        <ToolFileList entries={presentation.entries} />
        {presentation.entryNotes.length > 0 && (
          <pre className="tool-activity-item-output tool-file-notes">{presentation.entryNotes.join('\n')}</pre>
        )}
      </ToolPanel>
    );
  }
  if (presentation.outputLanguage) {
    return (
      <ToolPanel className={className} kind="code" copyValue={full.outputText}>
        <ToolCode rows={toolCodeRowsPlain(presentation.outputText)} language={presentation.outputLanguage} />
      </ToolPanel>
    );
  }
  if (richOutput) {
    return (
      <ToolPanel className={className} bare copyValue={full.outputText}>
        <ToolActivityRichBody text={presentation.outputText} fallbackClassName="tool-activity-item-output" />
      </ToolPanel>
    );
  }
  return (
    <ToolPanel className={className} kind="text" copyValue={full.outputText}>
      <pre className="tool-activity-item-output">{outputText}</pre>
    </ToolPanel>
  );
}

function renderToolActivityFields(presentation: ToolActivityPresentation) {
  return (
    <section className="tool-activity-item-section">
      <span>{TOOL_DETAIL_LABELS.arguments}</span>
      <dl className="tool-activity-item-fields">
        {presentation.fields.map((field) => (
          <React.Fragment key={field.key}>
            <dt>{field.label}</dt>
            <dd>{field.value}</dd>
          </React.Fragment>
        ))}
      </dl>
    </section>
  );
}

/** A file change: its full path on one quiet line (copy at the far right; the
 *  path opens the side diff pane where there is one), then the diff in its
 *  own outlined frame that scrolls under the fixed path line. */
function renderToolActivityDiff(patch: string, full: ToolActivityPresentation, onOpenDiff: (() => void) | null) {
  const path = full.targetPath || diffTargetPath(full.diffPatch);
  return (
    <section className="tool-activity-item-section tool-diff-block">
      <div className="tool-diff-path">
        {onOpenDiff ? (
          <button type="button" className="tool-diff-path-link" title={t('View changes')} onClick={onOpenDiff}>
            {path}
          </button>
        ) : (
          <span className="tool-diff-path-text">{path}</span>
        )}
        <CopyControl
          value={full.diffPatch}
          label="Copy diff for {{value0}}"
          labelOptions={{ value0: path }}
          className="tool-detail-copy"
        />
      </div>
      <div className="tool-diff-frame">
        <CodeDiff patch={patch} target={full.targetPath} />
      </div>
    </section>
  );
}

/** A call the expansion setting opened shows a preview: a command whole and
 *  five lines of its output, or a capped height for anything else. A
 *  quiet "… +N lines" note under it lifts the cap, as does opening by hand. */
function ToolActivityPreview({
  mode,
  hiddenLines,
  truncated,
  onShowMore,
  metaLine,
  footer,
  children,
}: {
  mode: ToolActivityPreviewMode | null;
  hiddenLines: number;
  truncated: boolean;
  onShowMore: (() => void) | null;
  metaLine: string;
  footer: ReactNode;
  children: ReactNode;
}) {
  const frameRef = useRef<HTMLDivElement>(null);
  const [clipped, setClipped] = useState(false);
  useLayoutEffect(() => {
    const frame = frameRef.current;
    const content = frame?.firstElementChild;
    if (!mode || !frame || !content) {
      setClipped(false);
      return;
    }
    // Each box the preview actually cuts is marked, so only it fades out.
    // All geometry is read first, then attributes are written, and only
    // where the value changed, so no read forces a layout the writes dirtied.
    const measure = () => {
      const elements = [...frame.querySelectorAll(PREVIEW_CUT_SELECTOR)];
      const cuts = elements.map((element) => element.scrollHeight > element.clientHeight + 1);
      elements.forEach((element, index) => {
        if (element.hasAttribute('data-preview-cut') !== cuts[index]) {
          element.toggleAttribute('data-preview-cut', cuts[index]);
        }
      });
      setClipped(cuts.includes(true));
    };
    if (typeof ResizeObserver !== 'function') {
      measure();
      return;
    }
    // Its first delivery lands before paint, so it is the initial measure.
    const observer = new ResizeObserver(measure);
    observer.observe(frame);
    observer.observe(content);
    return () => observer.disconnect();
  }, [mode]);
  const more = Boolean(mode && onShowMore && (hiddenLines > 0 || truncated || clipped));
  return (
    <div className="tool-activity-item-body-inner">
      {metaLine && <p className="tool-activity-item-meta">{metaLine}</p>}
      <div className="tool-activity-preview" data-clamped={mode ?? 'false'} ref={frameRef}>
        <div>{children}</div>
      </div>
      {more && onShowMore && (
        <button
          type="button"
          className="tool-activity-preview-more"
          onPointerDown={(event) => event.stopPropagation()}
          onClick={onShowMore}
        >
          {hiddenLines > 0 ? t('… +{{lines}} lines', { lines: hiddenLines }) : t('… Show more')}
        </button>
      )}
      {footer}
    </div>
  );
}

// Every detail section a tool item can carry: command output, structured rows,
// a preview, a before/after replacement, arguments, a diff, and plain output.
export function renderToolActivityDetails(
  full: ToolActivityPresentation,
  contentId: string,
  onShowMore: (() => void) | null,
  onOpenDiff: (() => void) | null,
  footer: ReactNode,
  mode: ToolActivityPreviewMode | null,
  richOutput: boolean
) {
  const capped = mode === 'height' ? capPresentation(full) : null;
  const presentation = capped ? capped.view : full;
  const output = mode === 'lines' ? previewOutputLines(full.outputText) : { text: presentation.outputText, hidden: 0 };
  const rawMetaLine = toolActivityMetaLine(full);
  const headerAlreadyShowsMeta =
    !full.headerSubject &&
    full.tone === 'neutral' &&
    Boolean(full.metaText) &&
    rawMetaLine === toolActivityMetaLine({ ...full, resultLabel: '', fields: [], fieldsInline: false });
  const metaLine = headerAlreadyShowsMeta ? '' : rawMetaLine;
  return (
    <div className="tool-activity-item-body" id={contentId}>
      <ToolActivityPreview
        mode={mode}
        hiddenLines={output.hidden}
        truncated={Boolean(capped?.cut)}
        onShowMore={onShowMore}
        metaLine={metaLine}
        footer={footer}
      >
        {presentation.targets.length > 0 && presentation.sections.length === 0 && (
          <section className="tool-activity-item-section">
            <span>{TOOL_DETAIL_LABELS.targets}</span>
            <ul className="tool-activity-targets">
              {presentation.targets.map((target, index) => (
                // biome-ignore lint/suspicious/noArrayIndexKey: targets can repeat; the position within the list is the identity.
                <li key={`${target}:${index}`}>{target}</li>
              ))}
            </ul>
          </section>
        )}
        {presentation.structuredRows.length > 0 && renderToolActivityStructured(presentation)}
        {presentation.promptText && (
          <ToolPanel
            className="tool-activity-item-section"
            kind="prose"
            label={TOOL_DETAIL_LABELS.prompt}
            copyValue={full.promptText}
          >
            <ToolActivityBody text={presentation.promptText} className="tool-activity-item-prompt" />
          </ToolPanel>
        )}
        {presentation.sections.length > 0 && (
          <ToolPanel
            className="tool-activity-item-section tool-activity-item-result-block"
            kind="code"
            copyValue={presentation.sectionCopyText}
          >
            <ToolSections sections={presentation.sections} />
          </ToolPanel>
        )}
        {(presentation.beforeText || presentation.afterText) && renderToolActivityReplacement(presentation, full)}
        {presentation.fields.length > 0 && !presentation.fieldsInline && renderToolActivityFields(presentation)}
        {presentation.command && renderToolActivityTerminal(presentation, output.text, full)}
        {presentation.outputNote && !(presentation.command && presentation.tone === 'error') && (
          // A failed command's exit already stands on its row.
          <p className="tool-activity-item-note">{presentation.outputNote}</p>
        )}
        {presentation.diffPatch && renderToolActivityDiff(presentation.diffPatch, full, onOpenDiff)}
        {presentation.outputText &&
          !presentation.command &&
          presentation.sections.length === 0 &&
          renderToolActivityOutput(presentation, output.text, full, richOutput)}
        {presentation.outputNotice && <p className="tool-activity-item-note">{presentation.outputNotice}</p>}
      </ToolActivityPreview>
    </div>
  );
}
