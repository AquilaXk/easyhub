import {
  AppWindow,
  Bot,
  Brain,
  Brush,
  ChevronRight,
  Code2,
  FileSpreadsheet,
  GitBranch,
  Globe,
  Layers3,
  Monitor,
  PackageOpen,
  Plug,
  Settings2,
  Sparkles,
} from 'lucide-react';
import React, { useContext, useEffect, useId, useLayoutEffect, useMemo, useRef } from 'react';
import {
  deriveToolCardModel,
  deriveToolOutcomeTone,
  splitLineDeltaTokens,
} from '../../../../packages/protocol-client/src/rows/tool-card-model.mjs';
import {
  classifyToolCategory,
  formatToolSurface,
} from '../../../../packages/protocol-client/src/rows/tool-surface.mjs';
import { BrowserPeekLine, browserOpenedPage, SavedSignInLines } from './browser-peek-line';
import { useToolOutcomeUnknown } from './connection-link-store';
import type { TranscriptItem } from './desktop-types';
import { t } from './i18n';
import { MxIcon } from './MxIcon';
import { requestSessionDiffTurn } from './session-diff-focus';
import { TurnChangesContext, useToolTurn } from './TurnChangesCard';
import { TerminalPeekLines } from './terminal-peek-line';
import { type ToolActivityExpansion, toolActivityCallExpands, useToolActivityView } from './tool-activity-expansion';
import { FullToolOutputButton, useFullToolOutput } from './tool-full-output';
import { useToolOutputPrefetch } from './tool-output-prefetch';
import { TranscriptArtifacts } from './transcript-artifacts-ui';
import { ToolComputerReadinessCard } from './transcript-computer-card';
import {
  type DetailLinePart,
  outcomeUnknownPresentation,
  renderToolActivityDetails,
  renderToolActivityHeader,
  warmToolMarkdownBody,
} from './transcript-tool/activity-render';
import {
  Elapsed,
  type LineCounts,
  ToolBrowserPageCard,
  ToolDiffCounts,
  ToolWorkingStatus,
  toolItemStartedAt,
} from './transcript-tool/browser-card';
import {
  captureAnchorViewportY,
  restoreAnchorViewportY,
  toolActivityDisclosureKey,
  toolDisclosureKey,
  useRememberedDisclosure,
  useToolActivityDisclosure,
} from './transcript-tool/disclosure';
import {
  desktopToolActivityBrowserPage,
  desktopToolActivityCategory,
  desktopToolActivityItemPresentation,
  desktopToolActivitySummary,
  diffTargetPath,
  flattenedToolActivityItems,
  isHookApprovalDenialToolItem,
  type ToolCardModel,
  toolItemDone,
  toolItemHasDiff,
} from './transcript-tool-model';
import { ToolCopyGateContext } from './transcript-tool-panel';
import { resolveToolActivityPreviewState } from './transcript-tool-preview';
import { toolActivityBackgroundTask } from './transcript-tool-result';
import { rememberVisualizeTabTitles, visualizeCallTabTitle } from './visualize-card-model';

export {
  outcomeUnknownPresentation,
  ToolActivityRichBody,
  ToolRowOutcome,
  toolActivityMetaLine,
  toolActivityOutcomeText,
  warmToolMarkdownBody,
} from './transcript-tool/activity-render';
export { resetToolDisclosureScope } from './transcript-tool/disclosure';

interface ToolActivityGroupProps {
  items: readonly TranscriptItem[];
  disclosureScope?: string;
  /** The turn the group belongs to; scopes what is asked once per task. */
  turnKey?: string;
  /** The turn is still running and ends in this group: its next call lands
   *  here, so the group does not read finished between two calls. */
  running?: boolean;
}

/** The live projection rebuilds a group's items array on every tick from the
 *  same item objects; element identity is what decides a re-render. */
function sameToolActivityGroupProps(previous: ToolActivityGroupProps, next: ToolActivityGroupProps): boolean {
  if ((previous.disclosureScope ?? '') !== (next.disclosureScope ?? '')) return false;
  if ((previous.turnKey ?? '') !== (next.turnKey ?? '')) return false;
  if (Boolean(previous.running) !== Boolean(next.running)) return false;
  if (previous.items === next.items) return true;
  return (
    previous.items.length === next.items.length && previous.items.every((item, index) => item === next.items[index])
  );
}

/** The lines every file change of a group adds and removes. */
function groupLineCounts(calls: readonly TranscriptItem[]): LineCounts {
  const total: LineCounts = { additions: 0, deletions: 0 };
  for (const item of calls) {
    if (desktopToolActivityCategory(item.name, item.args) !== 'Patch') continue;
    const counts = desktopToolActivityItemPresentation(item).diffCounts;
    if (!counts) continue;
    total.additions += counts.additions;
    total.deletions += counts.deletions;
  }
  return total;
}

/** Memoized: every TranscriptList render re-invokes renderRow for each row. */
export const ToolActivityGroup = React.memo(function ToolActivityGroup({
  items,
  disclosureScope = '',
  turnKey = '',
  running = false,
}: ToolActivityGroupProps) {
  const { mode, key: viewKey } = useToolActivityView();
  void warmToolMarkdownBody();
  const disclosureKey = toolActivityDisclosureKey(items, disclosureScope, viewKey);
  const calls = useMemo(() => flattenedToolActivityItems(items), [items]);
  // Before the rows render: they name a visualize tab by the title it opened with.
  useMemo(() => rememberVisualizeTabTitles(disclosureScope, items), [disclosureScope, items]);
  const [open, toggleOpen] = useRememberedDisclosure(
    disclosureKey,
    calls.some((item) => toolActivityCallExpands(item, mode))
  );
  const userToggledRef = useRef(false);
  const headerButtonRef = useRef<HTMLButtonElement | null>(null);
  const pendingAnchorRef = useRef<ReturnType<typeof captureAnchorViewportY>>(null);
  const handleToggleOpen = () => {
    pendingAnchorRef.current = captureAnchorViewportY(headerButtonRef.current);
    userToggledRef.current = true;
    toggleOpen();
  };
  const { rendered, expanded, animating, onTransitionEnd } = useToolActivityDisclosure(open, userToggledRef);
  // biome-ignore lint/correctness/useExhaustiveDependencies: open/expanded trigger post-toggle anchor restoration.
  useLayoutEffect(() => {
    const anchor = pendingAnchorRef.current;
    if (!anchor) return;
    pendingAnchorRef.current = null;
    restoreAnchorViewportY(anchor);
  }, [open, expanded]);
  const contentId = useId();
  const outcomeUnknown = useToolOutcomeUnknown();
  const pending = items.some((item) => !toolItemDone(item) && !outcomeUnknown(item.id));
  // Past tense only once nothing in the group runs, a background command
  // included, and the turn will add no more calls to it.
  const settled = useMemo(
    () =>
      !running &&
      calls.every(
        (item) =>
          toolItemDone(item) &&
          !(
            desktopToolActivityCategory(item.name, item.args) === 'Shell' &&
            toolActivityBackgroundTask(String(item.result ?? item.rawResult ?? ''))?.running
          )
      ),
    [calls, running]
  );
  const summary = useMemo(() => desktopToolActivitySummary(items, settled), [items, settled]);
  // Settled changes count as soon as they land; a call still running (or
  // failed) has no counts yet, and the running readout stays its own.
  const lineCounts = useMemo(() => groupLineCounts(calls), [calls]);
  const browserPage = useMemo(() => desktopToolActivityBrowserPage(items), [items]);
  const openedPage = useMemo(() => browserOpenedPage(items), [items]);
  const label = summary || t('Tool use');
  // An older group on a phone holds cut outputs: read them while the reader
  // rests nearby, so opening a call shows its whole output at once.
  const groupRef = useRef<HTMLElement | null>(null);
  useToolOutputPrefetch(groupRef, disclosureScope, calls);
  // The readout times only work that is running now, so it is absent while
  // the model thinks between calls.
  const pendingStartedAt = useMemo(() => {
    const starts = calls
      .filter((item) => !toolItemDone(item))
      .map(toolItemStartedAt)
      .filter((value) => value > 0);
    return starts.length ? Math.min(...starts) : 0;
  }, [calls]);

  return (
    <article
      ref={groupRef}
      className="tool-activity"
      data-surface="desktop"
      data-open={open ? 'true' : 'false'}
      data-rendered={rendered ? 'true' : 'false'}
    >
      <button
        ref={headerButtonRef}
        type="button"
        className="tool-header tool-activity-header"
        onPointerDown={(event) => event.stopPropagation()}
        onClick={handleToggleOpen}
        aria-expanded={open}
        aria-controls={contentId}
      >
        <span className="tool-title tool-activity-title" title={label}>
          <b>{label}</b>
        </span>
        <ToolDiffCounts counts={lineCounts} />
        {pending && (
          <span className="sr-only" role="status">
            {t('Running')}
          </span>
        )}
        {pending && <ToolWorkingStatus startedAt={pendingStartedAt} />}
        <span className="tool-chevron" aria-hidden="true">
          <ChevronRight size={16} />
        </span>
      </button>
      {rendered && (
        <div
          className="tool-activity-reveal"
          data-expanded={expanded ? 'true' : 'false'}
          data-disclosure-animating={animating ? 'true' : undefined}
          onTransitionEnd={onTransitionEnd}
        >
          <div className="tool-activity-reveal-clip">
            <div className="tool-activity-content" id={contentId}>
              <ToolActivityDetails items={calls} disclosureKey={disclosureKey} mode={mode} scope={disclosureScope} />
            </div>
          </div>
        </div>
      )}
      {/* A page the agent opened shows its own tab; only a navigation left
          without one gets the address card. */}
      {openedPage ? (
        <BrowserPeekLine sessionId={disclosureScope} page={openedPage} />
      ) : (
        browserPage && <ToolBrowserPageCard page={browserPage} sessionId={disclosureScope} />
      )}
      <SavedSignInLines items={items} />
      <TerminalPeekLines items={items} sessionId={disclosureScope} />
      <ToolComputerReadinessCard items={items} taskKey={`${disclosureScope}|${turnKey}`} />
      <TranscriptArtifacts items={items} />
    </article>
  );
}, sameToolActivityGroupProps);

function activityItemKey(item: TranscriptItem, index: number): string {
  return String(item.id ?? `${String(item.name || 'tool')}:${index}`);
}

function disclosureChildKey(parent: string, id: string): string {
  return parent ? `${parent}:item:${id}` : '';
}

/** One row per call, in call order: the group summary above is the only
 *  roll-up, so every row below it is the same kind of thing. */
function ToolActivityDetails({
  items,
  disclosureKey,
  mode,
  scope,
}: {
  items: readonly TranscriptItem[];
  disclosureKey: string;
  mode: ToolActivityExpansion;
  scope: string;
}) {
  const contentId = useId();
  return (
    <div className="tool-activity-details">
      {items.map((item, index) => {
        const key = activityItemKey(item, index);
        return (
          <ToolActivityItem
            key={key}
            item={item}
            disclosureKey={disclosureChildKey(disclosureKey, key)}
            defaultOpen={toolActivityCallExpands(item, mode)}
            contentId={`${contentId}-item-${index}`}
            scope={scope}
          />
        );
      })}
    </div>
  );
}

function ToolActivityItem({
  item: shownItem,
  disclosureKey,
  defaultOpen,
  contentId,
  scope,
}: {
  item: TranscriptItem;
  disclosureKey: string;
  defaultOpen: boolean;
  contentId: string;
  scope: string;
}) {
  const [open, onToggle, chosen, keepOpen] = useRememberedDisclosure(disclosureKey, defaultOpen);
  const fullOutput = useFullToolOutput(scope, shownItem, open);
  const item = fullOutput.item;
  const outcomeUnknown = useToolOutcomeUnknown()(item.id);
  const visualizeTabTitle = visualizeCallTabTitle(scope, item);
  const presentation = useMemo(() => {
    const base = desktopToolActivityItemPresentation(item, undefined, { visualizeTabTitle });
    return outcomeUnknown && base.pending ? outcomeUnknownPresentation(base) : base;
  }, [item, outcomeUnknown, visualizeTabTitle]);
  // A settled file change opens in place; its path line also opens the side
  // diff pane on that file (with the way back to the list), where a session
  // has that pane: on that turn's own changes, once the turn has recorded them
  // (while it runs, the inline diff stands alone).
  const turnChanges = useContext(TurnChangesContext);
  const { checkpointId, boundary, visualized } = useToolTurn();
  let diffPath = '';
  if (!presentation.pending) {
    diffPath = presentation.diffPatch ? diffTargetPath(presentation.diffPatch) : presentation.diffDigestPath;
  }
  const openDiff =
    diffPath && checkpointId && turnChanges?.sessionId && turnChanges.onOpenSessionDiff
      ? () => {
          // The diff names its file under the call's folder, not the record's root.
          requestSessionDiffTurn(turnChanges.sessionId, { checkpointId, boundary }, diffPath, {
            cwd: presentation.diffCwd,
            visualized,
          });
          turnChanges.onOpenSessionDiff?.();
        }
      : null;
  const panelOpen = open && presentation.hasDetails;
  const userToggledRef = useRef(false);
  const handleToggle = () => {
    userToggledRef.current = true;
    onToggle();
  };
  const { rendered, expanded, animating, onTransitionEnd } = useToolActivityDisclosure(panelOpen, userToggledRef);
  const copyGate = useMemo(
    () => (fullOutput.copyPending ? { load: fullOutput.load, failed: fullOutput.failed } : null),
    [fullOutput.copyPending, fullOutput.load, fullOutput.failed]
  );
  const resolvedPreview =
    rendered && presentation.hasDetails ? resolveToolActivityPreviewState(presentation, !chosen) : null;

  return (
    <article
      className={`tool-activity-item ${presentation.tone}`}
      data-open={open ? 'true' : 'false'}
      data-expanded={expanded ? 'true' : 'false'}
      data-rendered={rendered && presentation.hasDetails ? 'true' : 'false'}
      data-disclosure-animating={animating ? 'true' : undefined}
      onTransitionEnd={onTransitionEnd}
    >
      {renderToolActivityHeader({
        presentation,
        open,
        onToggle: handleToggle,
        contentId,
        startedAt: toolItemStartedAt(item),
      })}
      <ToolCopyGateContext.Provider value={copyGate}>
        {resolvedPreview &&
          renderToolActivityDetails(
            presentation,
            contentId,
            chosen ? null : keepOpen,
            openDiff,
            <FullToolOutputButton output={fullOutput} />,
            resolvedPreview.mode,
            resolvedPreview.richOutput
          )}
      </ToolCopyGateContext.Provider>
    </article>
  );
}

export function ToolCard({ item, disclosureScope = '' }: { item: TranscriptItem; disclosureScope?: string }) {
  const disclosureKey = toolDisclosureKey(item, disclosureScope);
  const [open, toggleOpen] = useRememberedDisclosure(disclosureKey);
  const contentId = useId();
  const done = toolItemDone(item);
  const startedAt = Number(item.startedAt || 0);
  const callFailedCount = Math.max(0, Number(item.callErrorCount || 0));
  const exitFailedCount = Math.max(0, Number(item.exitErrorCount || 0));
  const denied = isHookApprovalDenialToolItem(item);
  const surface = formatToolSurface(item.name, item.args);
  const category = classifyToolCategory(item.name, surface.args);
  const rawResult = item.result ?? item.rawResult;
  const model = useMemo(
    () =>
      deriveToolCardModel({
        name: item.name,
        args: item.args,
        result: item.result,
        rawResult: item.rawResult,
        isError: item.isError,
        errorCount: item.errorCount,
        callErrorCount: item.callErrorCount,
        exitErrorCount: item.exitErrorCount,
        count: item.count,
        completedCount: done ? Math.max(1, Math.round(Number(item.count || 1))) : 0,
        startedAt: item.startedAt,
        completedAt: item.completedAt,
        aggregate: Boolean(item.aggregate),
        categories: item.categories,
        doneCategories: item.doneCategories,
        headerFinalized: item.headerFinalized,
        // A pending card is derived at zero elapsed ("Running"); the ticking
        // `<Elapsed>` leaf appends the live time, so the card never re-renders
        // per second.
        nowMs: done ? undefined : startedAt || undefined,
      }) as ToolCardModel,
    [item, done, startedAt]
  );
  const hasResult = typeof rawResult === 'string' ? Boolean(rawResult.trim()) : rawResult != null;
  const hasDetails = Boolean(model.detailLine);
  const count = Math.max(1, Math.round(Number(item.count || 1)));
  const partialMutation = callFailedCount > 0 && toolItemHasDiff(item);
  const outcomeTone = deriveToolOutcomeTone({
    pending: model.pending,
    groupCount: count,
    callFailedCount,
    exitFailedCount,
    terminalStatus: denied ? 'denied' : model.terminalStatus,
    partialMutation,
  });
  const failure = outcomeTone === 'error';
  const warning = outcomeTone === 'warning';
  const previousFailure = useRef(failure);
  const failureArrived = failure && !previousFailure.current;
  useEffect(() => {
    previousFailure.current = failure;
  }, [failure]);
  const errorCard = (failure || warning) && hasResult;
  const detailRowVisible = Boolean(model.detailLine) && open;
  return (
    <article
      className={`tool-card ${failure ? 'failed' : ''} ${warning ? 'warning' : ''} ${failureArrived ? 'failure-arrived' : ''} ${done ? 'settled' : ''}`}
      data-category={category}
      data-kind={errorCard ? 'tool-error-card' : undefined}
      data-open={open ? 'true' : 'false'}
    >
      <button
        type="button"
        className="tool-header"
        disabled={!hasDetails}
        onPointerDown={(event) => event.stopPropagation()}
        onClick={toggleOpen}
        aria-expanded={hasDetails ? open : undefined}
        aria-controls={hasDetails ? contentId : undefined}
      >
        <span className="tool-icon">{toolIcon(category)}</span>
        <span
          className="tool-title"
          title={[model.labelText, model.summaryText ? `(${model.summaryText})` : ''].filter(Boolean).join(' ')}
        >
          <b
            data-component={item.aggregate ? 'tool-count-summary' : 'tool-status-title'}
            data-active={!done ? 'true' : 'false'}
          >
            {model.labelText}
          </b>
        </span>
        {model.headerFailureText && (
          <span className={`tool-state ${warning ? 'warning' : 'failed'}`} role="status">
            {model.headerFailureText}
          </span>
        )}
        {!done && (
          <span className="sr-only" role="status">
            {t('Running')}
          </span>
        )}
        {hasDetails && (
          <span className="tool-chevron" aria-hidden="true">
            <ChevronRight size={16} />
          </span>
        )}
      </button>
      {detailRowVisible && (
        <div className="tool-detail-line" id={contentId} data-component="tool-collapsed-summary">
          <span className="tool-detail-text" data-placeholder={model.detailIsPlaceholder || undefined}>
            {(splitLineDeltaTokens(model.detailLine) as DetailLinePart[]).map((part, index) =>
              part.delta ? (
                // biome-ignore lint/suspicious/noArrayIndexKey: tokens of one detail line; the position is the identity.
                <em key={index} data-delta={part.delta}>
                  {part.text}
                </em>
              ) : (
                // biome-ignore lint/suspicious/noArrayIndexKey: tokens of one detail line; the position is the identity.
                <React.Fragment key={index}>{part.text}</React.Fragment>
              )
            )}
            {model.detailIsPlaceholder && !done && startedAt > 0 && <Elapsed startedAt={startedAt} prefix=" · " />}
          </span>
        </div>
      )}
      <TranscriptArtifacts items={[item]} />
    </article>
  );
}

const TOOL_CATEGORY_ICONS: Record<string, React.ReactNode> = {
  Patch: <Code2 size={16} />,
  Read: <MxIcon name="open-file" size={16} />,
  Search: <MxIcon name="magnifying-glass" size={16} />,
  'Web Research': <Globe size={16} />,
  Shell: <MxIcon name="terminal" size={16} />,
  Git: <GitBranch size={16} />,
  Agent: <Bot size={16} />,
  Task: <MxIcon name="tasks" size={16} />,
  Memory: <Brain size={16} />,
  MCP: <Plug size={16} />,
  Skill: <Sparkles size={16} />,
  Load: <PackageOpen size={16} />,
  Setup: <Settings2 size={16} />,
  Browser: <AppWindow size={16} />,
  Computer: <Monitor size={16} />,
  Office: <FileSpreadsheet size={16} />,
  Media: <MxIcon name="photo" size={16} />,
  Tidy: <Brush size={16} />,
};

function toolIcon(category: unknown) {
  return TOOL_CATEGORY_ICONS[String(category)] ?? <Layers3 size={16} />;
}
