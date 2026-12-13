import { type RefObject, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react';

import type { DesktopApi, DesktopDocumentPreviewPages } from '../../shared/contract';
import type { VisualizePaneSource, VisualizePaneView } from '../../shared/visualize';
import { withVisualizeOverlay } from '../../shared/visualize-annotations';
import { withVisualizeFeedbackScript } from '../../shared/visualize-feedback';
import { emptyStateHost } from '../empty-state-host';
import { t } from '../i18n';
import { servePageFetches, withPageFetchBridge } from '../page-fetch-bridge';
import { useMediaSessionEpoch } from '../remote-file-preview';
import { loadSandboxedPage } from '../sandboxed-page-preview';
import { InlinePaneContent } from '../VisualizeInline';
import { serveBlockedNetwork, withBlockedNetwork, withBlockedNetworkReporter } from '../visualize-blocked-network';
import { serveFrameZoom, withFrameZoomBridge } from '../visualize-frame-zoom';
import { remoteInlinePageSource } from '../visualize-inline-remote';
import { reportVisualizeBlockedNetwork } from '../visualize-store';
import { type FrameBufferSpec, PaneContent, revokesNetwork, useFrameBuffer } from './frame-buffer';

const DOCUMENT_PAGE_BATCH = 4;
type DocumentPages = DesktopDocumentPreviewPages['pages'];

/** The nearest ancestor of `node` that scrolls vertically, if any. */
function scrollParent(node: HTMLElement): HTMLElement | null {
  for (let parent = node.parentElement; parent; parent = parent.parentElement) {
    if (/(auto|scroll|overlay)/.test(getComputedStyle(parent).overflowY)) return parent;
  }
  return null;
}

/** Whether `node` is shown and inside both the window and `scroller`'s box.
 *  Without a rendering engine (no checkVisibility) it counts as in view. */
function shownInView(node: HTMLElement, scroller: HTMLElement | null): boolean {
  if (typeof node.checkVisibility !== 'function') return true;
  if (!node.checkVisibility()) return false;
  const rect = node.getBoundingClientRect();
  let top = 0;
  let bottom = window.innerHeight;
  if (scroller) {
    const box = scroller.getBoundingClientRect();
    top = Math.max(top, box.top);
    bottom = Math.min(bottom, box.bottom);
  }
  return rect.bottom >= top && rect.top <= bottom;
}

function RemoteDocumentPages({
  label,
  read,
  onFail,
}: {
  label: string;
  read(pages: number[], maxWidth: number): Promise<DesktopDocumentPreviewPages>;
  onFail(): void;
}) {
  const [state, setState] = useState<{ pages: DocumentPages; count: number | null; error: string }>({
    pages: [],
    count: null,
    error: '',
  });
  const live = useRef(state);
  live.current = state;
  const busy = useRef(false);
  const alive = useRef(true);
  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
    };
  }, []);
  const box = useRef<HTMLDivElement>(null);
  const [sentinel, setSentinel] = useState<HTMLDivElement | null>(null);
  const load = useCallback(() => {
    const current = live.current;
    const start = current.pages.length + 1;
    if (busy.current || current.error || (current.count !== null && start > current.count)) return;
    const end = current.count === null ? start : Math.min(current.count, start + DOCUMENT_PAGE_BATCH - 1);
    const pages = Array.from({ length: end - start + 1 }, (_, offset) => start + offset);
    const width = Math.round((box.current?.clientWidth || 800) * (window.devicePixelRatio || 1));
    busy.current = true;
    read(pages, width).then(
      (result) => {
        busy.current = false;
        if (!alive.current) return;
        const added = result.pages.filter((page) => page.page >= start);
        setState({
          pages: [...current.pages, ...added].sort((left, right) => left.page - right.page),
          // No new page means nothing more will come: stop asking.
          count: added.length ? result.pageCount : current.pages.length,
          error: '',
        });
      },
      (reason: unknown) => {
        busy.current = false;
        if (!alive.current) return;
        if (!current.pages.length) onFail();
        else setState({ ...current, error: reason instanceof Error ? reason.message : String(reason) });
      }
    );
  }, [read, onFail]);
  // No IntersectionObserver: while one exists, Chromium runs a main-thread frame on every vsync as long as any animation runs in the window.
  // biome-ignore lint/correctness/useExhaustiveDependencies: a new batch is the trigger
  useEffect(() => {
    if (!sentinel) return undefined;
    const scroller = scrollParent(sentinel);
    const check = () => {
      if (shownInView(sentinel, scroller)) load();
    };
    check();
    document.addEventListener('scroll', check, { capture: true, passive: true });
    window.addEventListener('resize', check);
    // A hidden pane shown again gives the sentinel a box.
    const observer = typeof ResizeObserver === 'function' ? new ResizeObserver(check) : null;
    observer?.observe(sentinel);
    return () => {
      document.removeEventListener('scroll', check, { capture: true });
      window.removeEventListener('resize', check);
      observer?.disconnect();
    };
  }, [sentinel, load, state.pages.length]);
  const finished = state.count !== null && state.pages.length >= state.count;
  return (
    <div ref={box} className="visualize-document-pages" role="document" aria-label={label}>
      {state.pages.map((page) => (
        <img
          key={page.page}
          src={`data:${page.mime};base64,${page.base64}`}
          width={page.width}
          height={page.height}
          alt={`${label} ${page.page}`}
        />
      ))}
      {state.error ? <div className="visualize-document-more">{state.error}</div> : null}
      {finished || state.error ? null : (
        <div ref={setSentinel} className="visualize-document-more">
          {t('Loading…')}
        </div>
      )}
    </div>
  );
}

/** Runs a remote page in its opaque-origin frame with the bridges it needs
 *  (feedback script, annotation overlay, file fetches when `pagePath` is set,
 *  zoom, network policy). Returns the teardown. */
function mountRemotePage({
  frame,
  srcdoc,
  marks,
  pagePath,
  servesFetches,
  fetchRef,
  networkAllowed,
  report,
  onShown,
}: {
  frame: HTMLIFrameElement;
  srcdoc: string;
  marks: Array<{ selector: string; label: string }>;
  pagePath: string | undefined;
  servesFetches: boolean;
  fetchRef: RefObject<VisualizePaneSource['fetch']>;
  networkAllowed: boolean;
  report(url: string, resource: string): void;
  /** The page has painted (or will not): see loadSandboxedPage. */
  onShown(): void;
}): () => void {
  let page = withVisualizeOverlay(withVisualizeFeedbackScript(srcdoc), marks);
  if (servesFetches && pagePath !== undefined) page = withPageFetchBridge(page, pagePath);
  page = withFrameZoomBridge(page);
  const unload = loadSandboxedPage(
    frame,
    networkAllowed ? withBlockedNetworkReporter(page) : withBlockedNetwork(page),
    onShown
  );
  const unserve = servesFetches
    ? servePageFetches(
        frame,
        (reference) => fetchRef.current?.(reference) ?? Promise.reject(new Error('The page is not loaded.'))
      )
    : undefined;
  const unzoom = serveFrameZoom(frame);
  // Reporting stays on either way: the frame's own CSP refuses some requests even when the tab allows network.
  const unblocked = serveBlockedNetwork(frame, report);
  return () => {
    unload();
    unserve?.();
    unzoom();
    unblocked();
  };
}

interface RemotePageSpec extends FrameBufferSpec {
  srcdoc: string;
  pageId: string | undefined;
  pagePath: string | undefined;
  servesFetches: boolean;
  marks: Array<{ selector: string; label: string }>;
  marksKey: string;
  networkAllowed: boolean;
}

const sameRemotePage = (left: RemotePageSpec, right: RemotePageSpec): boolean =>
  left.srcdoc === right.srcdoc &&
  left.pageId === right.pageId &&
  left.pagePath === right.pagePath &&
  left.servesFetches === right.servesFetches &&
  left.marksKey === right.marksKey &&
  left.networkAllowed === right.networkAllowed;

/** One remote page frame: its page is mounted once, for its whole life. */
function RemotePageFrame({
  spec,
  title,
  pending,
  frameRef,
  fetchRef,
  report,
  onShown,
}: {
  spec: RemotePageSpec;
  title: string;
  pending: boolean;
  frameRef: RefObject<HTMLIFrameElement | null>;
  fetchRef: RefObject<VisualizePaneSource['fetch']>;
  report(url: string, resource: string): void;
  onShown?(): void;
}) {
  const [frame, setFrame] = useState<HTMLIFrameElement | null>(null);
  const latest = useRef({ report, onShown });
  latest.current = { report, onShown };
  useLayoutEffect(() => {
    frameRef.current = frame;
    return () => {
      if (frameRef.current === frame) frameRef.current = null;
    };
  }, [frame, frameRef]);
  // biome-ignore lint/correctness/useExhaustiveDependencies: a frame's spec never changes (a new one is a new frame)
  useEffect(() => {
    if (!frame) return undefined;
    return mountRemotePage({
      frame,
      srcdoc: spec.srcdoc,
      marks: spec.marks,
      pagePath: spec.pagePath,
      servesFetches: spec.servesFetches,
      fetchRef,
      networkAllowed: spec.networkAllowed,
      report: (url, resource) => latest.current.report(url, resource),
      onShown: () => latest.current.onShown?.(),
    });
  }, [frame]);
  return (
    <iframe
      ref={setFrame}
      title={title}
      sandbox="allow-scripts allow-forms allow-modals"
      referrerPolicy="no-referrer"
      allow="fullscreen"
      className={pending ? 'visualize-frame-pending' : undefined}
      aria-hidden={pending || undefined}
      tabIndex={pending ? -1 : undefined}
    />
  );
}

/** A remote page, double-buffered like a desktop pane frame: changed content
 *  loads behind the shown page and replaces it once painted, at its scroll. */
function RemoteBufferedPage({
  title,
  fetchRef,
  report,
  ...content
}: Omit<RemotePageSpec, 'marksKey'> & {
  title: string;
  fetchRef: RefObject<VisualizePaneSource['fetch']>;
  report(url: string, resource: string): void;
}) {
  const { doc, srcdoc, pageId, pagePath, servesFetches, networkAllowed } = content;
  // Marks change with the tab state; the page reloads to show the new set.
  const marksKey = JSON.stringify(content.marks);
  // biome-ignore lint/correctness/useExhaustiveDependencies: marksKey stands for marks
  const spec = useMemo(
    () => ({ doc, srcdoc, pageId, pagePath, servesFetches, marks: content.marks, marksKey, networkAllowed }),
    [doc, srcdoc, pageId, pagePath, servesFetches, marksKey, networkAllowed]
  );
  const { front, back, frontFrame, backFrame, backLoaded } = useFrameBuffer(spec, sameRemotePage, true, revokesNetwork);
  const frameProps = { title, fetchRef, report };
  return (
    <div className="visualize-frame-stack">
      <RemotePageFrame key={front.id} spec={front} pending={false} frameRef={frontFrame} {...frameProps} />
      {back ? (
        <RemotePageFrame key={back.id} spec={back} pending frameRef={backFrame} onShown={backLoaded} {...frameProps} />
      ) : null}
    </div>
  );
}

export function RemotePaneContent({
  pane,
  sessionId,
  tabId,
  index,
  load,
  networkAllowed,
  marks,
  revision = 0,
}: {
  pane: VisualizePaneView;
  sessionId: string;
  tabId: string;
  index: number;
  /** A page pane stays mounted across revisions and reads its file again
   *  (the same page keeps its frame); other panes remount per revision. */
  revision?: number;
  load: NonNullable<DesktopApi['visualizePaneSource']>;
  /** The desktop user allowed outside network for this tab's pages. */
  networkAllowed: boolean;
  /** This pane's annotation marks. */
  marks: Array<{ selector: string; label: string }>;
}) {
  const [source, setSource] = useState<VisualizePaneSource | null>(null);
  const [error, setError] = useState('');
  // Inline content rides the tab state; the pane remounts per revision.
  const inline = useRef(pane.inline);
  // A PDF / Office pane is drawn as page images when the host can make them.
  const readPages = window.easyhubDesktop?.visualizePanePages;
  const [pagesFailed, setPagesFailed] = useState(false);
  const asPages = (pane.kind === 'pdf' || pane.kind === 'document') && !pane.inline && !!readPages && !pagesFailed;
  const pages = useCallback(
    (list: number[], maxWidth: number) =>
      readPages
        ? readPages(sessionId, tabId, index, { pages: list, maxWidth })
        : Promise.reject(new Error('Page images are unavailable.')),
    [readPages, sessionId, tabId, index]
  );
  const pagesUnavailable = useCallback(() => setPagesFailed(true), []);
  // A media-lane URL embeds the media session: a reconnect resolves it again.
  // Only media panes use the lane; a page keeps its frame across reconnects.
  const sessionEpoch = useMediaSessionEpoch();
  const mediaEpoch = pane.kind === 'image' || pane.kind === 'audio' || pane.kind === 'video' ? sessionEpoch : 0;
  // biome-ignore lint/correctness/useExhaustiveDependencies: a new media session and a page's revision are triggers
  useEffect(() => {
    if (asPages) return undefined;
    let alive = true;
    let url = '';
    (inline.current ? remoteInlinePageSource(inline.current) : load(sessionId, tabId, index)).then(
      (next) => {
        url = next.url ?? '';
        if (!alive) {
          if (url) URL.revokeObjectURL(url);
          return;
        }
        setError('');
        setSource(next);
      },
      (reason) => {
        if (alive) setError(reason instanceof Error ? reason.message : String(reason));
      }
    );
    return () => {
      alive = false;
      if (url.startsWith('blob:')) URL.revokeObjectURL(url);
    };
  }, [load, sessionId, tabId, index, asPages, mediaEpoch, revision]);
  // A revision's load is a new source object; the frame reloads only for a
  // different page (content identity, document, path), while the page's
  // fetch handler follows the latest load.
  const fetchRef = useRef(source?.fetch);
  fetchRef.current = source?.fetch;
  if (asPages) return <RemoteDocumentPages label={pane.label} read={pages} onFail={pagesUnavailable} />;
  // A failed reload (a relay reconnect mid-read) keeps the page it had.
  if (error && !source && pane.inline) {
    // The interactive page could not be built here: the static render stands in.
    return (
      <div className="visualize-script-pane">
        <div className="visualize-script-gate" role="status">
          {t('The interactive view is unavailable here; showing a static render.')}
        </div>
        <InlinePaneContent pane={{ ...pane, kind: 'inline' }} />
      </div>
    );
  }
  if (!source) {
    return (
      <div className="visualize-empty mx-empty-state" ref={emptyStateHost}>
        {error || t('Loading…')}
      </div>
    );
  }
  if (source.srcdoc !== undefined) {
    return (
      <RemoteBufferedPage
        title={pane.label}
        doc={`${pane.target}\0${pane.version ?? ''}`}
        srcdoc={source.srcdoc}
        pageId={source.contentId}
        pagePath={source.page}
        servesFetches={!!source.fetch}
        marks={marks}
        networkAllowed={networkAllowed}
        fetchRef={fetchRef}
        report={(url, resource) => reportVisualizeBlockedNetwork(sessionId, tabId, index, url, resource)}
      />
    );
  }
  return <PaneContent pane={{ ...pane, url: source.url ?? '' }} />;
}
