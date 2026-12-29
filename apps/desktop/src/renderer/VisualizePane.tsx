import { ListTree, MessageSquarePlus, SlidersHorizontal } from 'lucide-react';
import { useEffect, useLayoutEffect, useRef, useState } from 'react';

import { visualizeCommentKind } from '../shared/visualize-comment-kinds';
import { emptyStateHost } from './empty-state-host';
import { t } from './i18n';
import { cancelLayoutFrame, scheduleLayoutFrame } from './interaction-frame-scheduler';
import { useMobileBack } from './mobile-back';
import { DockHeaderRow } from './pane-dock-chrome';
import { SurfaceActiveContext, useSurfaceActive } from './surface-activity';
import { markTabStripFades } from './tab-strip-fades';
import { startElementPin, useVisualizeInspection, VisualizeElements } from './VisualizeElements';
import { announceVisualizeCommentMode, useVisualizeFeedbackBridge } from './VisualizeFeedback';
import { useVisualizePanelExtras } from './VisualizePanelExtras';
import { VisualizeTweaksDrawer } from './VisualizeTweaks';
import {
  VisualizeBodies,
  VisualizeProblemList,
  type VisualizeTab,
  VisualizeTabStrip,
  VisualizeZoomPill,
} from './visualize-pane/pane-chrome';
import { type SavedVisualizePageState, VisualizePageLifecycleManager } from './visualize-pane/page-lifecycle';
import { setVisualizeSoloPane, useVisualizeSoloPane, visualizeSoloStep } from './visualize-solo-pane';
import {
  activateVisualizeTab,
  allowVisualizeReveal,
  markVisualizePanelHidden,
  markVisualizePanelShown,
  setVisualizePanelOnScreen,
  useVisualizeMissingTarget,
  useVisualizeState,
  useVisualizeUpdatedTabs,
  VISUALIZE_SIDE_BY_SIDE_MIN_WIDTH,
  visualizeHeaderActions,
  visualizePanesStacked,
} from './visualize-store';
import { useVisualizeTweaksRevision, visualizeTabHasTweaks } from './visualize-tweaks-store';
import { useVisualizeZoom } from './visualize-zoom';
import { useZoomBarVisible, zoomBarAction } from './zoom-bar-pref';
import './visualize.css';

export {
  VISUALIZE_KEPT_TABS,
  visualizeKeptTabs,
  visualizePaneChipLabel,
  visualizePaneTitle,
} from './visualize-pane/pane-chrome';

/** The tab strip's ref; keeps the selected tab in view when the strip scrolls,
 *  also once the strip has its final width (the panel opening or being resized
 *  narrows it). The run changes width with the strip and with the tab count. */
function useVisualizeStripReveal(active: boolean, tabId: string, stripTabs: number) {
  const strip = useRef<HTMLDivElement>(null);
  // biome-ignore lint/correctness/useExhaustiveDependencies: the tab count is a trigger (a closed tab narrows the run)
  useEffect(() => {
    const element = strip.current;
    if (!active || !element) return;
    const reveal = () => {
      // The whole chip (its badge and close button too), not just the label.
      if (tabId) {
        element
          .querySelector<HTMLElement>('.browser-tab.is-active')
          ?.scrollIntoView({ block: 'nearest', inline: 'nearest' });
      }
      markTabStripFades(element);
    };
    reveal();
    const observer = new ResizeObserver(reveal);
    observer.observe(element);
    return () => observer.disconnect();
  }, [active, tabId, stripTabs]);
  return strip;
}

function visualizeWidthBucket(px: number): number {
  if (px <= 0) return 0;
  return px < VISUALIZE_SIDE_BY_SIDE_MIN_WIDTH ? 1 : VISUALIZE_SIDE_BY_SIDE_MIN_WIDTH;
}

/** Quantizes an element's width to the stacked-pane breakpoint so horizontal
 *  drag resizing does not re-render VisualizePane on every pixel. */
function useElementWidth(element: HTMLElement | null): number {
  const [width, setWidth] = useState(0);
  useLayoutEffect(() => {
    if (!element) return;
    setWidth(visualizeWidthBucket(element.getBoundingClientRect().width));
    if (typeof ResizeObserver === 'undefined') return;
    const frameKey = {};
    let pending: number | null = null;
    const observer = new ResizeObserver((entries) => {
      const next = entries.at(-1)?.contentRect.width;
      if (next === undefined) return;
      pending = visualizeWidthBucket(next);
      scheduleLayoutFrame(frameKey, () => {
        if (pending === null) return;
        const measured = pending;
        pending = null;
        setWidth((current) => (current === measured ? current : measured));
      });
    });
    observer.observe(element);
    return () => {
      observer.disconnect();
      cancelLayoutFrame(frameKey);
    };
  }, [element]);
  return width;
}

/** Tells the main process the size of the panel's content while the panel is
 *  shown, so the agent's off-screen inspect / check lay pages out at it. */
function useReportPanelSize(element: HTMLElement | null, active: boolean) {
  useEffect(() => {
    const report = window.easyhubDesktop?.visualizePanelSize;
    if (!active || !element || !report || typeof ResizeObserver === 'undefined') return;
    let lastW = 0;
    let lastH = 0;
    let timer: ReturnType<typeof setTimeout> | null = null;
    const send = (box: { width: number; height: number }) => {
      const width = Math.round(box.width);
      const height = Math.round(box.height);
      if (width < 1 || height < 1 || (width === lastW && height === lastH)) return;
      lastW = width;
      lastH = height;
      void report({ width, height }).catch(() => undefined);
    };
    send(element.getBoundingClientRect());
    const observer = new ResizeObserver((entries) => {
      const box = entries.at(-1)?.contentRect;
      if (!box) return;
      if (timer !== null) clearTimeout(timer);
      timer = setTimeout(() => {
        timer = null;
        send(box);
      }, 120);
    });
    observer.observe(element);
    return () => {
      observer.disconnect();
      if (timer !== null) clearTimeout(timer);
    };
  }, [element, active]);
}

/** Comment mode: off by default and per session; Esc or the toggle ends it.
 *  `commenting` is the mode on a tab with something to comment on; the toolbar
 *  action is there only for such a tab. */
function useVisualizeCommentMode(sessionId: string, tab: VisualizeTab | null, body: HTMLDivElement | null) {
  const [comment, setComment] = useState(false);
  // biome-ignore lint/correctness/useExhaustiveDependencies: sessionId is the reset trigger
  useEffect(() => setComment(false), [sessionId]);
  const commentKinds = (tab?.panes ?? []).filter((pane) => visualizeCommentKind(pane.kind)).map((pane) => pane.kind);
  const commentable = commentKinds.length > 0;
  // The mode explains itself once, as a toast; no bar stays under the header.
  const commenting = comment && commentable;
  // biome-ignore lint/correctness/useExhaustiveDependencies: turning the mode on is the trigger
  useEffect(() => {
    if (commenting) announceVisualizeCommentMode(commentKinds);
  }, [commenting]);
  useVisualizeFeedbackBridge({ sessionId, tab, body, comment: commenting, setComment });
  const commentAction = commentable
    ? [
        {
          id: 'comment',
          label: t('Comment'),
          icon: MessageSquarePlus,
          inline: true,
          checked: comment,
          onSelect: () => setComment(!comment),
        },
      ]
    : [];
  return { commenting, setComment, commentAction };
}

/** The Elements outline and the Tweaks drawer of the active tab, with their
 *  toolbar actions. */
function useVisualizeDrawers(sessionId: string, tab: VisualizeTab | null, body: HTMLDivElement | null) {
  const tabId = tab?.id ?? '';
  // Elements: the active HTML tab read as an outline, interactive elements and
  // layout findings; the findings count shows in the open view's heading.
  const [elementsOpen, setElementsOpen] = useState(false);
  const inspection = useVisualizeInspection({ body, tab, enabled: elementsOpen });
  const hasHtml = Boolean(tab?.panes.some((pane) => pane.kind === 'html'));
  const elementsAction = hasHtml
    ? [
        {
          id: 'elements',
          label: t('Elements'),
          icon: ListTree,
          checked: elementsOpen,
          checkbox: true,
          onSelect: () => {
            if (!elementsOpen) inspection.refresh();
            setElementsOpen(!elementsOpen);
          },
        },
      ]
    : [];

  // Tweaks: a toolbar button only while the active tab's page declares some;
  // it opens the controls drawer under the toolbar.
  useVisualizeTweaksRevision();
  const [tweaksOpen, setTweaksOpen] = useState(false);
  // A drawer or outline the user opened belongs to that tab: another tab starts clean.
  // biome-ignore lint/correctness/useExhaustiveDependencies: the active tab is the reset trigger
  useEffect(() => {
    setTweaksOpen(false);
    setElementsOpen(false);
  }, [sessionId, tabId]);
  const hasTweaks = tab ? visualizeTabHasTweaks(sessionId, tab) : false;
  const tweaksAction = hasTweaks
    ? [
        {
          id: 'tweaks',
          label: t('Tweaks'),
          icon: SlidersHorizontal,
          checked: tweaksOpen,
          checkbox: true,
          onSelect: () => setTweaksOpen(!tweaksOpen),
        },
      ]
    : [];
  return {
    elementsOpen,
    setElementsOpen,
    inspection,
    hasHtml,
    elementsAction,
    tweaksOpen,
    setTweaksOpen,
    hasTweaks,
    tweaksAction,
  };
}

/** While one pane is shown alone: ←/→ step through the panes, Esc returns to
 *  the split (comment mode keeps Esc for itself: it passes `active` false).
 *  Typing never switches. */
function useVisualizeSoloKeys({
  active,
  solo,
  sessionId,
  tabId,
  paneCount,
}: {
  active: boolean;
  solo: number | null;
  sessionId: string;
  tabId: string;
  paneCount: number;
}) {
  useMobileBack(active && solo !== null, () => setVisualizeSoloPane(sessionId, tabId, null));
  useEffect(() => {
    if (!active || solo === null) return undefined;
    const onKey = (event: KeyboardEvent) => {
      if (event.defaultPrevented || event.altKey || event.ctrlKey || event.metaKey) return;
      const target = event.target as HTMLElement | null;
      if (target?.closest('input, textarea, select, [contenteditable="true"]')) return;
      if (event.key === 'Escape') setVisualizeSoloPane(sessionId, tabId, null);
      else if (event.key === 'ArrowLeft' || event.key === 'ArrowRight') {
        setVisualizeSoloPane(sessionId, tabId, visualizeSoloStep(solo, paneCount, event.key === 'ArrowLeft' ? -1 : 1));
      } else return;
      event.preventDefault();
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [active, solo, sessionId, tabId, paneCount]);
}

/** The shown tab and up to 4 recently viewed tabs, unloading hidden tabs after
 *  10s of inactivity while saving and restoring scroll/form state transparently. */
function useKeptTabs(tabs: VisualizeTab[], tabId: string, panelActive: boolean) {
  const captureRefs = useRef(new Map<string, () => SavedVisualizePageState | null>());
  const [, setRevision] = useState(0);
  const managerRef = useRef<VisualizePageLifecycleManager | null>(null);
  if (!managerRef.current) {
    managerRef.current = new VisualizePageLifecycleManager({
      captureState: (id) => captureRefs.current.get(id)?.() ?? null,
      onChange: () => setRevision((value) => value + 1),
    });
  }
  const manager = managerRef.current;
  useEffect(() => () => manager.dispose(), [manager]);

  const tabIds = tabs.map((candidate) => candidate.id);
  const tabKey = tabIds.join('\n');
  // Sync synchronously during render so newly activated tabs mount on the first frame.
  manager.syncTabs(tabIds);
  manager.setPanelVisible(panelActive);
  if (tabId) manager.activate(tabId);

  // Keep timers aligned across tab set / active / visibility changes.
  // biome-ignore lint/correctness/useExhaustiveDependencies: tabKey carries tabIds
  useEffect(() => {
    manager.syncTabs(tabIds);
    manager.setPanelVisible(panelActive);
    if (tabId) manager.activate(tabId);
  }, [manager, tabKey, tabId, panelActive]);

  const keptIds = manager.liveTabIds();
  // Mount order, never the viewing or the state's order (an agent's reopen
  // moves its tab last): a moved iframe would reload.
  const mounted = useRef<string[]>([]);
  const stay = mounted.current.filter((id) => keptIds.includes(id));
  mounted.current = [
    ...stay,
    ...tabs.filter((candidate) => keptIds.includes(candidate.id) && !stay.includes(candidate.id)).map(({ id }) => id),
  ];
  const keptTabs = mounted.current.flatMap((id) => tabs.filter((candidate) => candidate.id === id));
  const registerCaptureRef = (id: string, capture: (() => SavedVisualizePageState | null) | null) => {
    if (capture) captureRefs.current.set(id, capture);
    else captureRefs.current.delete(id);
  };
  const consumeSavedState = (id: string) => manager.consumeSavedState(id);
  return { keptTabs, registerCaptureRef, consumeSavedState };
}

/** Remembers whether the session's panel is on screen, and closes the panel
 *  when its last tab closes. */
function useVisualizePanelLifecycle(sessionId: string, active: boolean, tabCount: number, onClose: () => void) {
  // Remember whether this session's panel is on screen so a renderer reload
  // brings it back. Leaving the session is not hiding it; moving this pane's
  // dock to another view (or closing it) is.
  const shown = useRef({ sessionId: '', active: false });
  useEffect(() => {
    const previous = shown.current;
    if (active) markVisualizePanelShown(sessionId);
    else if (previous.active && previous.sessionId === sessionId) markVisualizePanelHidden(sessionId);
    shown.current = { sessionId, active };
    // On screen now: the open policy keeps the user's tab pick while it is.
    if (!active) return undefined;
    setVisualizePanelOnScreen(sessionId, true);
    return () => setVisualizePanelOnScreen(sessionId, false);
  }, [sessionId, active]);

  // Closing the last tab (the user's × or the agent's close) closes the
  // panel instead of leaving it empty. Unlike the header ×, the next agent
  // open may reveal it again.
  const seen = useRef({ sessionId, count: tabCount });
  // biome-ignore lint/correctness/useExhaustiveDependencies: the tab count reaching zero is the trigger; onClose is read at that moment
  useEffect(() => {
    const previous = seen.current;
    seen.current = { sessionId, count: tabCount };
    if (!active || previous.sessionId !== sessionId || previous.count === 0 || tabCount > 0) return;
    onClose();
    allowVisualizeReveal(sessionId);
  }, [sessionId, active, tabCount]);
}

export function VisualizePane({ sessionId, active, onClose }: { sessionId: string; active: boolean; onClose(): void }) {
  const state = useVisualizeState(sessionId);
  // Present only on a paired remote client.
  const remoteSource = window.easyhubDesktop?.visualizePaneSource;
  const tab = state.tabs.find((candidate) => candidate.id === state.active) ?? state.tabs.at(-1) ?? null;
  const tabId = tab?.id ?? '';
  // A chat card's file that is gone: said in place of the active tab, named in full by the tooltip.
  const missing = useVisualizeMissingTarget(sessionId);
  const missingNotice = missing ? (
    <div className="visualize-empty mx-empty-state" ref={emptyStateHost} role="status" title={missing}>
      {t('File not found.')}
    </div>
  ) : null;
  // The tab whose actions and chrome the panel offers: none while the line hides it.
  const chromeTab = missing ? null : tab;
  // The tab whose page-problem list is expanded.
  const [problemsOpen, setProblemsOpen] = useState('');
  const toggleProblems = (id: string, selected: boolean) => {
    if (!selected) activateVisualizeTab(sessionId, id);
    setProblemsOpen(selected && problemsOpen === id ? '' : id);
  };

  useVisualizePanelLifecycle(sessionId, active, state.tabs.length, onClose);
  // Tabs opened or updated behind the user's pick wear a dot until viewed.
  const updated = useVisualizeUpdatedTabs(sessionId);

  // Keep the selected tab in view when the strip scrolls, also once the strip
  // has its final width (the panel opening or being resized narrows it).
  // The run changes width with the strip and with the tab count.
  const strip = useVisualizeStripReveal(active, tabId, state.tabs.length);

  // Panes stack when the body is too narrow to give each a usable width.
  const [body, setBody] = useState<HTMLDivElement | null>(null);
  const bodyWidth = useElementWidth(body);
  useReportPanelSize(body, active);
  // One pane of a split tab shown alone (visualize-solo-pane): the others stay
  // mounted (no page reloads), only hidden.
  const paneCount = tab?.panes.length ?? 0;
  const solo = useVisualizeSoloPane(sessionId, tabId, paneCount);
  const showSolo = (index: number | null) => setVisualizeSoloPane(sessionId, tabId, index);
  const visiblePanes = solo === null ? paneCount : 1;
  const stacked = tab ? visualizePanesStacked(bodyWidth, visiblePanes) : false;

  // The shown tab and up to 4 recently viewed tabs (hidden tabs unload after 10s with state save/restore).
  const { keptTabs, registerCaptureRef, consumeSavedState } = useKeptTabs(state.tabs, tabId, active);

  // Content scale of the active tab; the zoom bar is a shared preference.
  const [panel, setPanel] = useState<HTMLElement | null>(null);
  const zoomBarVisible = useZoomBarVisible();
  const zoomControl = useVisualizeZoom({
    panel,
    // Not the revision: a reload of the tab's files keeps the user's zoom.
    scopeKey: tab ? `${sessionId}\0${tab.id}` : '',
    enabled: active && Boolean(chromeTab),
  });
  const { scale: zoom, setScale: setZoom } = zoomControl;
  const zoomable = Boolean(chromeTab?.panes.some((pane) => pane.kind !== 'audio' && pane.kind !== 'video'));

  const { commenting, setComment, commentAction } = useVisualizeCommentMode(sessionId, chromeTab, body);

  useVisualizeSoloKeys({ active: active && !commenting && !missing, solo, sessionId, tabId, paneCount });

  const {
    elementsOpen,
    setElementsOpen,
    inspection,
    hasHtml,
    elementsAction,
    tweaksOpen,
    setTweaksOpen,
    hasTweaks,
    tweaksAction,
  } = useVisualizeDrawers(sessionId, chromeTab, body);

  // "All visuals", the source toggle and the export menu.
  const extras = useVisualizePanelExtras(sessionId, state, chromeTab, Boolean(remoteSource), active);

  useMobileBack(active && Boolean(chromeTab?.problems?.length && problemsOpen === chromeTab.id), () =>
    setProblemsOpen('')
  );
  useMobileBack(active && Boolean(chromeTab && hasTweaks && tweaksOpen), () => setTweaksOpen(false));
  useMobileBack(active && Boolean(chromeTab && hasHtml && elementsOpen), () => setElementsOpen(false));
  useMobileBack(active && commenting, () => setComment(false));

  const left = (
    <VisualizeTabStrip
      sessionId={sessionId}
      tabs={state.tabs}
      activeId={missing ? undefined : tab?.id}
      strip={strip}
      updated={updated}
      problemsOpen={problemsOpen}
      onToggleProblems={toggleProblems}
    />
  );
  const parentSurfaceActive = useSurfaceActive();
  return (
    <SurfaceActiveContext.Provider value={parentSurfaceActive && active}>
      <section ref={setPanel} className="visualize-pane" aria-label={t('Visualize')} hidden={!active || undefined}>
        <DockHeaderRow
          className="session-diff-header"
          ariaLabel={t('Visualize')}
          left={left}
          actions={visualizeHeaderActions([
            ...extras.actions,
            ...elementsAction,
            ...tweaksAction,
            ...commentAction,
            zoomBarAction(),
          ])}
          onClose={onClose}
        />
        {chromeTab?.problems?.length && problemsOpen === chromeTab.id ? <VisualizeProblemList tab={chromeTab} /> : null}
        {chromeTab && hasTweaks && tweaksOpen ? (
          <VisualizeTweaksDrawer sessionId={sessionId} tab={chromeTab} onHide={() => setTweaksOpen(false)} />
        ) : null}
        {extras.strips}
        {chromeTab && hasHtml && elementsOpen ? (
          <VisualizeElements
            tab={chromeTab}
            readings={inspection.readings}
            refresh={inspection.refresh}
            highlight={inspection.highlight}
            onClose={() => setElementsOpen(false)}
            onPin={(pane, selector) => startElementPin(chromeTab.id, pane, selector, setComment)}
          />
        ) : null}
        {tab ? (
          <VisualizeBodies
            sessionId={sessionId}
            keptTabs={keptTabs}
            activeId={missing ? '' : tab.id}
            panelActive={active}
            solo={solo}
            stacked={stacked}
            bodyWidth={bodyWidth}
            setBody={setBody}
            sourceOn={extras.sourceOn}
            remoteSource={remoteSource}
            commenting={commenting}
            zoom={zoomControl}
            showSolo={showSolo}
            notice={missingNotice}
            consumeSavedState={consumeSavedState}
            registerCaptureRef={registerCaptureRef}
          />
        ) : (
          (missingNotice ?? (
            <div className="visualize-empty mx-empty-state" ref={emptyStateHost}>
              {t('Results the agent shows will appear here.')}
            </div>
          ))
        )}
        {chromeTab && ((zoomable && zoomBarVisible) || paneCount > 1) && (
          <VisualizeZoomPill tab={chromeTab} solo={solo} zoom={zoom} setZoom={setZoom} showSolo={showSolo} />
        )}
      </section>
    </SurfaceActiveContext.Provider>
  );
}
