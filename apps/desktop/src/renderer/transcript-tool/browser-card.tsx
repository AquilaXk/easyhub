import { Globe } from 'lucide-react';
import React, { useState } from 'react';

import { useBrowserPageIdentity } from '../browser-page-identity';
import { browserPageRequestsAvailable, requestBrowserPage } from '../browser-page-request';
import { t } from '../i18n';
import { useLoadableFavicon } from '../link-kind-icon';
import { linkOpenTarget } from '../link-open-target';
import { openWebLinkInSystemBrowser, webLinkMenu } from '../MarkdownLink';
import { usePersistedThumbnail } from '../persisted-thumbnail';
import {
  elementMenuPoint,
  isContextMenuKey,
  pointerMenuPoint,
  ScmContextMenu,
  type ScmContextMenuState,
} from '../ScmContextMenu';
import { formatElapsed } from '../text-format';
import type { ToolActivityBrowserPage } from '../transcript-tool-model';
import { useClock } from '../use-clock';

/** When a tool call started (epoch ms). Transcript items carry their start as
 *  `at`; `startedAt` wins where a projection provides one. */
export function toolItemStartedAt(item: { startedAt?: unknown; at?: unknown }): number {
  const value = Number(item.startedAt || item.at || 0);
  return Number.isFinite(value) && value > 0 ? value : 0;
}

/** Elapsed (from 5s) while the work is pending, so the one-second tick stops
 *  with it. */
export function ToolWorkingStatus({ startedAt }: { startedAt: number }) {
  const now = useClock(startedAt > 0);
  const elapsedMs = startedAt ? now - startedAt : 0;
  if (elapsedMs < 5_000) return null;
  return (
    <span className="tool-working">
      <span className="tool-working-elapsed">{formatElapsed(elapsedMs)}</span>
    </span>
  );
}

/** Live elapsed text since `startedAt` (from `minMs`), ticking on its own so
 *  only this leaf re-renders each second. */
export const Elapsed = React.memo(function Elapsed({
  startedAt,
  prefix = '',
  minMs = 1_000,
}: {
  startedAt: number;
  prefix?: string;
  minMs?: number;
}) {
  const elapsedMs = Math.max(0, useClock(true) - startedAt);
  return elapsedMs >= minMs ? (
    <>
      {prefix}
      {formatElapsed(elapsedMs)}
    </>
  ) : null;
});

export type LineCounts = { additions: number; deletions: number };

/** Lines a change adds and removes as one split pill ("+12 −3"). Both halves
 *  show once either is non-zero, so a row of pills lines up; nothing changed
 *  draws nothing. */
export function ToolDiffCounts({ counts }: { counts: LineCounts | null }) {
  if (!counts || (counts.additions === 0 && counts.deletions === 0)) return null;
  return (
    <span
      className="tool-diff-counts"
      role="img"
      aria-label={t('Lines changed: +{{additions}} −{{deletions}}', counts)}
    >
      <i aria-hidden="true">+{counts.additions}</i>
      <em aria-hidden="true">−{counts.deletions}</em>
    </span>
  );
}

export function ToolBrowserPageCard({ page, sessionId }: { page: ToolActivityBrowserPage; sessionId: string }) {
  const [menu, setMenu] = useState<ScmContextMenuState | null>(null);
  // What the in-app browser saw there: a screenshot leads the card (its slot
  // is reserved meanwhile); the site icon and title stand in beside it,
  // else a globe and the address.
  const identity = useBrowserPageIdentity(page.url, { preview: true });
  const [faviconSrc, onFaviconError] = useLoadableFavicon(identity?.favicon);
  // The page's screenshot is kept per session + address, so the card still has
  // its picture after a restart, before (or without) the browser seeing it again.
  const thumbnail = usePersistedThumbnail(sessionId, `browser|${page.url}`, identity?.thumbnail || undefined);
  // A picture that fails to decode gives the slot back to the placeholder.
  const [shot, onShotError] = useLoadableFavicon(thumbnail);
  if (linkOpenTarget({ sessionId, paneAvailable: browserPageRequestsAvailable() }) !== 'pane') return null;
  const favicon = faviconSrc ? (
    <img
      className="transcript-browser-page-favicon"
      src={faviconSrc}
      alt=""
      draggable={false}
      onError={onFaviconError}
    />
  ) : null;
  // The thumbnail slot is always there at its final size: a quiet placeholder
  // until the picture arrives (or when it cannot be decoded), then the picture
  // in the same box, so the card never changes size when it loads.
  const body = (
    <>
      <span className="transcript-browser-page-thumb" aria-hidden="true">
        {shot ? (
          <img src={shot} alt="" draggable={false} onError={onShotError} />
        ) : (
          <Globe size={18} className="transcript-browser-page-thumb-empty" />
        )}
      </span>
      <span className="transcript-browser-page-copy" title={page.url}>
        <span className="transcript-browser-page-site">
          {favicon ?? <Globe size={14} aria-hidden="true" />}
          <span>{page.host}</span>
        </span>
        <b>{identity?.title || page.host}</b>
        {page.path && <small>{page.path}</small>}
      </span>
    </>
  );
  return (
    // biome-ignore lint/a11y/noStaticElementInteractions: wrapper only catches context-menu requests (right-click / menu key) bubbling from its child controls.
    <div
      className="transcript-browser-page"
      onContextMenu={(event) => {
        event.preventDefault();
        setMenu(webLinkMenu(sessionId, page.url, pointerMenuPoint(event)));
      }}
      onKeyDown={(event) => {
        if (!isContextMenuKey(event)) return;
        event.preventDefault();
        setMenu(webLinkMenu(sessionId, page.url, elementMenuPoint(event.currentTarget)));
      }}
    >
      {menu && <ScmContextMenu state={menu} onClose={() => setMenu(null)} />}
      {body}
      <button
        type="button"
        className="transcript-browser-page-open"
        onPointerDown={(event) => event.stopPropagation()}
        onClick={(event) => {
          if (event.ctrlKey || event.metaKey) openWebLinkInSystemBrowser(sessionId, page.url);
          else requestBrowserPage(sessionId, page.url);
        }}
        // Windows middle-click autoscroll swallows auxclick unless the press is cancelled.
        onMouseDown={(event) => {
          if (event.button === 1) event.preventDefault();
        }}
        onAuxClick={(event) => {
          if (event.button !== 1) return;
          event.preventDefault();
          openWebLinkInSystemBrowser(sessionId, page.url);
        }}
      >
        {t('Open')}
      </button>
    </div>
  );
}
