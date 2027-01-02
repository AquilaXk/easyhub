import { Columns3, Maximize2, X } from 'lucide-react';
import { type ReactNode, type RefObject, useEffect, useState } from 'react';

import type { DesktopApi } from '../../shared/contract';
import { type VisualizePaneView, visualizeProblemLocation } from '../../shared/visualize';
import { visualizePaneMarks } from '../../shared/visualize-annotations';
import { visualizeCommentKind } from '../../shared/visualize-comment-kinds';
import { emptyStateHost } from '../empty-state-host';
import { t } from '../i18n';
import { markTabStripFades, scrollTabStripByWheel } from '../tab-strip-fades';
import { VisualizeCommentLayer } from '../VisualizeFeedback';
import { InlinePaneContent } from '../VisualizeInline';
import { VisualizeSource } from '../VisualizeSource';
import { VisualizeIcon } from '../visualize-icon';
import { useVisualizeInlinePane, visualizeInlineDeferred } from '../visualize-inline-body';
import { visualizePaneHasSource } from '../visualize-source';
import {
  activateVisualizeTab,
  closeVisualizeTab,
  reportVisualizeRender,
  type useVisualizeState,
  visualizePanesStacked,
  visualizeTabTooltip,
} from '../visualize-store';
import {
  isTallImageForPanel,
  type useVisualizeZoom,
  useImagePaneDrag,
  useImagePaneTouch,
  VISUALIZE_ZOOM_PRESETS,
  VISUALIZE_ZOOM_RANGE,
  visualizeZoomStyle,
} from '../visualize-zoom';
import { ZoomPill } from '../ZoomPill';
import { stepSnapped } from '../zoom-range';
import { PaneContent } from './frame-buffer';
import type { SavedVisualizePageState } from './page-lifecycle';
import { RemotePaneContent } from './remote-pane';

export type VisualizeTab = ReturnType<typeof useVisualizeState>['tabs'][number];
type VisualizeZoom = ReturnType<typeof useVisualizeZoom>;

function problemOrigin(tab: VisualizeTab, problem: NonNullable<VisualizeTab['problems']>[number]): string {
  return [
    tab.panes.length > 1 ? tab.panes[problem.pane]?.label : '',
    typeof problem.version === 'number' ? t('kept v{{n}}', { n: problem.version }) : '',
  ]
    .filter(Boolean)
    .join(' ');
}

/** How many tabs keep their page mounted: the shown one and the ones viewed
 *  just before it, so switching among them never reloads a page. */
export const VISUALIZE_KEPT_TABS = 4;

/** The tabs to keep mounted: `shown` first, then the recently viewed ones. */
export function visualizeKeptTabs(shown: string, recent: readonly string[]): string[] {
  const ids = shown ? [shown, ...recent.filter((id) => id !== shown)] : [...recent];
  return ids.slice(0, VISUALIZE_KEPT_TABS);
}

/** A split-view cell's tooltip: its file name, behind "vN" for a kept version
 *  (and "Live" beside one when comparing), then the full target. */
export function visualizePaneTitle(tab: Pick<VisualizeTab, 'compare' | 'panes'>, pane: VisualizePaneView): string {
  let marker = '';
  if (pane.version !== undefined) marker = `v${pane.version}`;
  else if (tab.compare) marker = t('Live');
  return [[marker, pane.label].filter(Boolean).join(' · '), pane.target].join('\n');
}

/** A split pane's hover chip: its file name, behind "vN" for a kept version. */
export function visualizePaneChipLabel(pane: Pick<VisualizePaneView, 'label' | 'version'>): string {
  return pane.version === undefined ? pane.label : `v${pane.version} · ${pane.label}`;
}

type VisualizePaneContentInput = Parameters<typeof visualizePaneContent>[0];

/** An inline pane whose source the snapshot left out: drawn as usual once read. */
function DeferredInlinePane(props: VisualizePaneContentInput) {
  const { pane, error } = useVisualizeInlinePane(props.pane, {
    sessionId: props.sessionId,
    tabId: props.shown.id,
    revision: props.shown.revision,
    index: props.index,
  });
  if (error)
    return (
      <div className="visualize-empty mx-empty-state" ref={emptyStateHost}>
        {error}
      </div>
    );
  if (!pane)
    return (
      <div className="visualize-empty mx-empty-state" ref={emptyStateHost}>
        {t('Loading…')}
      </div>
    );
  return <>{visualizePaneContent({ ...props, pane }).content}</>;
}

/** What one pane of a kept tab shows, and whether its frame is double-buffered. */
function visualizePaneContent({
  sessionId,
  shown,
  pane,
  index,
  live,
  sourceOn,
  remoteSource,
  savedState,
  onCaptureStateRef,
}: {
  sessionId: string;
  shown: VisualizeTab;
  pane: VisualizePaneView;
  index: number;
  live: boolean;
  sourceOn: boolean;
  remoteSource: DesktopApi['visualizePaneSource'];
  savedState?: SavedVisualizePageState;
  onCaptureStateRef?: (capture: (() => SavedVisualizePageState | null) | null) => void;
}): { content: ReactNode; buffered: boolean; showSource: boolean } {
  const showSource = live && sourceOn && visualizePaneHasSource(pane);
  if (live && shown.missing) {
    // Desktop and paired device alike: the host reloads the tab (a new
    // revision) as soon as the file is back.
    return {
      content: (
        <div className="visualize-empty mx-empty-state" ref={emptyStateHost} role="status">
          {t('This file was removed. The tab reloads when it is back.')}
        </div>
      ),
      buffered: false,
      showSource,
    };
  }
  if (visualizeInlineDeferred(pane)) {
    // A paired device's snapshot left the source out: it is read now that the pane shows.
    return {
      content: (
        <DeferredInlinePane
          sessionId={sessionId}
          shown={shown}
          pane={pane}
          index={index}
          live={live}
          sourceOn={sourceOn}
          remoteSource={remoteSource}
        />
      ),
      buffered: false,
      showSource,
    };
  }
  if (showSource) {
    return {
      content: <VisualizeSource pane={pane} sessionId={sessionId} tabId={shown.id} index={index} />,
      buffered: false,
      showSource,
    };
  }
  if (pane.kind === 'inline') {
    // Inline content travels in the tab state (host and remote
    // alike) and renders here in the same dead sandbox.
    return {
      content: (
        <InlinePaneContent
          pane={pane}
          onRendered={(error) => reportVisualizeRender(sessionId, shown.id, index, pane.renderId, error)}
        />
      ),
      buffered: false,
      showSource,
    };
  }
  if (remoteSource) {
    // A page keeps its frame until the new revision's page is
    // read (unchanged content: no reload at all).
    const buffered = pane.kind === 'html' && !pane.inline;
    return {
      content: (
        <RemotePaneContent
          pane={pane}
          sessionId={sessionId}
          tabId={shown.id}
          index={index}
          revision={buffered ? shown.revision : 0}
          load={remoteSource}
          networkAllowed={shown.networkAllowed === true}
          marks={visualizePaneMarks(shown.annotations, index)}
        />
      ),
      buffered,
      showSource,
    };
  }
  // Pane frames double-buffer a reload, so the cell survives it.
  return {
    content: (
      <PaneContent
        pane={pane}
        revision={shown.revision}
        networkAllowed={shown.networkAllowed === true}
        initialSavedState={savedState}
        onCaptureStateRef={onCaptureStateRef}
      />
    ),
    buffered: pane.kind === 'html' || pane.kind === 'pdf' || pane.kind === 'document',
    showSource,
  };
}

/** One pane of a kept tab: its content plus the split's name chip and enlarge button. */
function VisualizePaneCell({
  sessionId,
  shown,
  pane,
  index,
  live,
  panelActive,
  solo,
  content,
  showSource,
  commenting,
  zoom,
  showSolo,
}: {
  sessionId: string;
  shown: VisualizeTab;
  pane: VisualizePaneView;
  index: number;
  live: boolean;
  panelActive: boolean;
  solo: number | null;
  content: ReactNode;
  showSource: boolean;
  commenting: boolean;
  zoom: VisualizeZoom;
  showSolo(index: number | null): void;
}) {
  // In the split, a click on a pane shows it alone — not while
  // commenting or reading source, and not on media (their controls
  // take clicks); the hover name chip works for every pane.
  const split = shown.panes.length > 1 && solo === null;
  const clickToSolo = split && !commenting && !showSource && pane.kind !== 'audio' && pane.kind !== 'video';
  // A shown image takes its own touches (pinch, pan, double tap); while
  // commenting the comment layer has them.
  const [paneContent, setPaneContent] = useState<HTMLDivElement | null>(null);
  const [tallImage, setTallImage] = useState(false);
  const imageInteractive = live && !commenting && !showSource && pane.kind === 'image';
  useImagePaneTouch(paneContent, imageInteractive, zoom);
  const { dragging, consumeDragged } = useImagePaneDrag(paneContent, imageInteractive, zoom.scale);

  // biome-ignore lint/correctness/useExhaustiveDependencies: pane.url re-triggers tall-image measurement when the image source changes
  useEffect(() => {
    if (!paneContent || pane.kind !== 'image' || showSource) {
      setTallImage(false);
      return undefined;
    }
    const checkTall = () => {
      const img = paneContent.querySelector<HTMLImageElement>('img');
      if (!img?.naturalWidth || !img.naturalHeight) return;
      const isTall = isTallImageForPanel(
        img.naturalWidth,
        img.naturalHeight,
        paneContent.clientWidth,
        paneContent.clientHeight
      );
      setTallImage((current) => (current === isTall ? current : isTall));
    };
    checkTall();
    const img = paneContent.querySelector<HTMLImageElement>('img');
    img?.addEventListener('load', checkTall);
    const observer = typeof ResizeObserver === 'function' ? new ResizeObserver(checkTall) : null;
    observer?.observe(paneContent);
    return () => {
      img?.removeEventListener('load', checkTall);
      observer?.disconnect();
    };
  }, [paneContent, pane.kind, pane.url, showSource]);

  const zoomDraggable = imageInteractive && zoom.scale > 1;
  return (
    // biome-ignore lint/a11y/noStaticElementInteractions: a pointer shortcut; the name chip is the keyboard path
    <div
      className={`visualize-pane-cell${solo === index ? ' is-solo' : ''}${clickToSolo ? ' is-zoomable' : ''}`}
      data-visualize-pane={index}
      title={split ? visualizePaneTitle(shown, pane) : undefined}
      onClick={
        clickToSolo
          ? () => {
              if (consumeDragged()) return;
              showSolo(index);
            }
          : undefined
      }
      onKeyDown={
        clickToSolo
          ? (event) => {
              if (event.target === event.currentTarget && (event.key === 'Enter' || event.key === ' ')) {
                event.preventDefault();
                showSolo(index);
              }
            }
          : undefined
      }
    >
      {split ? (
        <button
          type="button"
          className="visualize-pane-chip"
          aria-label={`${visualizePaneChipLabel(pane)} — ${t('Show alone')}`}
          onClick={(event) => {
            event.stopPropagation();
            showSolo(index);
          }}
        >
          {visualizePaneChipLabel(pane)}
        </button>
      ) : null}
      {split ? (
        // Phone only (CSS): taps go into the page or video, so the cell needs its own always-visible button.
        <button
          type="button"
          className="visualize-pane-enlarge"
          aria-label={`${visualizePaneChipLabel(pane)} — ${t('Show alone')}`}
          onClick={(event) => {
            event.stopPropagation();
            showSolo(index);
          }}
        >
          <Maximize2 size={16} aria-hidden="true" />
        </button>
      ) : null}
      <div
        ref={setPaneContent}
        className="visualize-pane-content"
        data-touch-zoom={imageInteractive ? '' : undefined}
        data-zoom-draggable={zoomDraggable ? 'true' : undefined}
        data-dragging={dragging ? 'true' : undefined}
        data-tall-image={tallImage ? 'true' : undefined}
      >
        <div
          className="visualize-zoom-layer"
          data-tall-image={tallImage ? 'true' : undefined}
          style={visualizeZoomStyle(live ? zoom.scale : 1, pane.kind)}
        >
          {content}
        </div>
        {live && visualizeCommentKind(pane.kind) && !showSource && (
          <VisualizeCommentLayer
            sessionId={sessionId}
            tab={shown}
            pane={pane}
            index={index}
            comment={commenting}
            active={panelActive && live && (solo === null || solo === index)}
          />
        )}
      </div>
    </div>
  );
}

function problemCountLabel(count: number): string {
  return count === 1 ? t('1 error') : t('{{count}} errors', { count });
}

/** The header's tab strip, or the plain title while there are no tabs. */
export function VisualizeTabStrip({
  sessionId,
  tabs,
  activeId,
  strip,
  updated,
  problemsOpen,
  onToggleProblems,
}: {
  sessionId: string;
  tabs: VisualizeTab[];
  activeId: string | undefined;
  strip: RefObject<HTMLDivElement | null>;
  updated: ReadonlySet<string>;
  problemsOpen: string;
  onToggleProblems(id: string, selected: boolean): void;
}) {
  if (!tabs.length) return <span className="dock-header-title">{t('Visualize')}</span>;
  return (
    <div
      ref={strip}
      className="visualize-tabs"
      role="tablist"
      aria-label={t('Visualize')}
      onScroll={(event) => markTabStripFades(event.currentTarget)}
      onWheel={scrollTabStripByWheel}
    >
      {tabs.map((candidate) => {
        const selected = candidate.id === activeId;
        return (
          <div
            key={candidate.id}
            className={`browser-tab dock-header-chip${selected ? ' is-active' : ''}`}
            data-visualize-tab-id={candidate.id}
          >
            <button
              type="button"
              role="tab"
              aria-selected={selected}
              className="browser-tab-select"
              title={visualizeTabTooltip(candidate)}
              onClick={() => activateVisualizeTab(sessionId, candidate.id)}
            >
              <VisualizeIcon size={14} aria-hidden="true" />
              <span>{candidate.label}</span>
              {updated.has(candidate.id) && !selected ? (
                <span className="visualize-tab-updated" role="img" aria-label={t('Updated')} title={t('Updated')} />
              ) : null}
            </button>
            {candidate.problems?.length ? (
              <button
                type="button"
                className="visualize-problem-badge"
                aria-expanded={selected && problemsOpen === candidate.id}
                title={t('Page problems')}
                onClick={() => onToggleProblems(candidate.id, selected)}
              >
                {problemCountLabel(candidate.problems.length)}
              </button>
            ) : null}
            <button
              type="button"
              className="browser-tab-close"
              aria-label={t('Close tab')}
              data-tooltip={t('Close tab')}
              onClick={() => closeVisualizeTab(sessionId, candidate.id)}
            >
              <X size={16} aria-hidden="true" />
            </button>
          </div>
        );
      })}
    </div>
  );
}

/** The expanded page-problem list of the active tab. */
export function VisualizeProblemList({ tab }: { tab: VisualizeTab }) {
  return (
    <ul className="visualize-problems" aria-label={t('Page problems')}>
      {(tab.problems ?? []).map((problem) => {
        const where = visualizeProblemLocation(problem);
        const origin = problemOrigin(tab, problem);
        return (
          <li key={`${problem.pane}:${problem.kind}:${problem.source}:${problem.line}:${problem.message}`}>
            {origin ? <span className="visualize-problem-origin">{origin}</span> : null}
            <span className="visualize-problem-kind">{problem.kind}</span>
            <span className="visualize-problem-message">{problem.message}</span>
            {where ? <code className="visualize-problem-source">{where}</code> : null}
            {problem.count > 1 ? <span className="visualize-problem-count">×{problem.count}</span> : null}
          </li>
        );
      })}
    </ul>
  );
}

/** The zoom pill; a split tab leads it with its view switch: ⫼ shows every
 *  pane side by side, a number shows that pane alone (←/→ step, Esc returns).
 *  The shown view reads pressed. */
export function VisualizeZoomPill({
  tab,
  solo,
  zoom,
  setZoom,
  showSolo,
}: {
  tab: VisualizeTab | null;
  solo: number | null;
  zoom: number;
  setZoom(scale: number): void;
  showSolo(index: number | null): void;
}) {
  const panes = tab && tab.panes.length > 1 ? tab.panes : [];
  return (
    <ZoomPill
      before={
        panes.length ? (
          <>
            <button
              type="button"
              className="browser-zoom-step visualize-view-pick"
              aria-pressed={solo === null}
              aria-label={t('Side by side')}
              data-tooltip={t('Side by side (Esc)')}
              onMouseDown={(event) => event.preventDefault()}
              onClick={() => showSolo(null)}
            >
              <Columns3 size={14} aria-hidden="true" />
            </button>
            {panes.map((pane, index) => {
              // The cell tooltip's first line: "vN" or "Live" when comparing, then the name.
              const name = `${index + 1} · ${visualizePaneTitle(tab as VisualizeTab, pane).split('\n')[0]}`;
              return (
                <button
                  // biome-ignore lint/suspicious/noArrayIndexKey: panes are positional (pane N is the Nth file), never reordered.
                  key={index}
                  type="button"
                  className="browser-zoom-step visualize-view-pick"
                  data-pane={index}
                  aria-pressed={solo === index}
                  aria-label={`${name} — ${t('Show alone')}`}
                  data-tooltip={name}
                  onMouseDown={(event) => event.preventDefault()}
                  onClick={() => showSolo(index)}
                >
                  {index + 1}
                </button>
              );
            })}
          </>
        ) : undefined
      }
      level={zoom}
      range={VISUALIZE_ZOOM_RANGE}
      presets={VISUALIZE_ZOOM_PRESETS}
      step={(current, direction) => stepSnapped(current, direction, VISUALIZE_ZOOM_RANGE)}
      onChange={setZoom}
      lead={{ label: t('Fit to window'), checked: zoom === 1, onSelect: () => setZoom(1) }}
    />
  );
}

/** The recently viewed tabs stay mounted, hidden: switching back shows the
 *  page as it was instead of reloading it (an empty pane, then the page
 *  painting again). Only the shown body is the panel's body. */
export function VisualizeBodies({
  sessionId,
  keptTabs,
  activeId,
  panelActive,
  solo,
  stacked,
  bodyWidth,
  setBody,
  sourceOn,
  remoteSource,
  commenting,
  zoom,
  showSolo,
  notice,
  consumeSavedState,
  registerCaptureRef,
}: {
  sessionId: string;
  keptTabs: VisualizeTab[];
  /** '' while `notice` stands in for the active tab (its body then stays mounted, kept). */
  activeId: string;
  panelActive: boolean;
  solo: number | null;
  stacked: boolean;
  bodyWidth: number;
  setBody(element: HTMLDivElement | null): void;
  sourceOn: boolean;
  remoteSource: DesktopApi['visualizePaneSource'];
  commenting: boolean;
  zoom: VisualizeZoom;
  showSolo(index: number | null): void;
  notice: ReactNode;
  consumeSavedState?(tabId: string): SavedVisualizePageState | undefined;
  registerCaptureRef?(tabId: string, capture: (() => SavedVisualizePageState | null) | null): void;
}) {
  return (
    <div className="visualize-bodies">
      {notice}
      {keptTabs.map((shown) => {
        const live = shown.id === activeId;
        const shownCount = shown.panes.length;
        const shownSolo = live ? solo : null;
        const shownStacked = live ? stacked : visualizePanesStacked(bodyWidth, shownCount);
        return (
          <div
            key={shown.id}
            ref={live ? setBody : undefined}
            className={`visualize-body${shownStacked ? ' is-stacked' : ''}${shown.compare && shownCount > 2 && !shownStacked && shownSolo === null ? ' is-compare-grid' : ''}${shownSolo === null ? '' : ' is-solo'}`}
            data-kept={live ? undefined : ''}
            aria-hidden={live ? undefined : true}
            inert={live ? undefined : true}
            data-visualize-body={live ? '' : undefined}
            data-visualize-session={live ? sessionId : undefined}
            data-visualize-tab={live ? shown.id : undefined}
          >
            {shown.panes.map((pane, index) => {
              const { content, buffered, showSource } = visualizePaneContent({
                sessionId,
                shown,
                pane,
                index,
                live,
                sourceOn,
                remoteSource,
                savedState: index === 0 ? consumeSavedState?.(shown.id) : undefined,
                onCaptureStateRef:
                  index === 0 && registerCaptureRef ? (fn) => registerCaptureRef(shown.id, fn) : undefined,
              });
              return (
                <VisualizePaneCell
                  // The revision remounts a pane when its file changed on disk
                  // (a buffered frame swaps in place instead).
                  // Panes are positional (pane N is the Nth file), never reordered.
                  key={buffered ? `${shown.id}:${index}` : `${shown.id}:${shown.revision}:${index}`}
                  sessionId={sessionId}
                  shown={shown}
                  pane={pane}
                  index={index}
                  live={live}
                  panelActive={panelActive}
                  solo={shownSolo}
                  content={content}
                  showSource={showSource}
                  commenting={live && commenting}
                  zoom={zoom}
                  showSolo={showSolo}
                />
              );
            })}
          </div>
        );
      })}
    </div>
  );
}
