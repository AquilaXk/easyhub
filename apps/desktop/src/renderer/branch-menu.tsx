import { type CSSProperties, type ReactNode, type RefObject, useEffect, useLayoutEffect, useRef } from 'react';
import { createPortal } from 'react-dom';

import { clampOverlayIntoView } from './anchored-panel';
import {
  BranchMenuContents,
  type BranchMenuContentsProps,
  BranchMenuFoot,
  BranchSheetHead,
  clearBranchMenuHeights,
  moveMenuFocus,
  useOneLineFoot,
} from './branch-menu/contents';
import { BranchNameDialog, WorktreeCarryDialog } from './branch-menu/dialogs';
import { menuDialog, startNewBranch, type useBranchMenuActions } from './branch-menu/hooks';
import { clearBranchMenuReads } from './branch-menu-data';
import { t } from './i18n';
import { IslandPanelHead } from './IslandPanelFoot';
import { closeOnUserScroll } from './menu-dismiss';
import { usePhoneSheet } from './phone-sheet';
import { touchPrimaryPointer } from './surface-input-focus';
import { useAnchoredPlacement } from './use-anchored-placement';
import type { BranchRow } from './worktree-branch-model';

export { releaseBranchMenuHeights, splitOtherBranchesCount } from './branch-menu/contents';
export { BranchNameDialog, WorktreeCarryDialog } from './branch-menu/dialogs';
export {
  type BranchMenuPending,
  type CarryChoice,
  startNewBranch,
  useBranchMenuActions,
  useBranchMenuOverlay,
} from './branch-menu/hooks';
export { useBranchMenuData } from './branch-menu-data';

/** For tests: forgets every cached menu read. */
export function clearBranchMenuCache(): void {
  clearBranchMenuHeights();
  clearBranchMenuReads();
}

function BranchWorktreeCheckbox({
  intent,
  disabled,
  unavailable,
  onToggle,
}: {
  intent: boolean;
  disabled: boolean;
  unavailable?: boolean;
  onToggle(): void;
}) {
  const isDisabled = disabled || Boolean(unavailable);
  return (
    <div className="branch-menu-worktree-option">
      <label className="branch-menu-worktree-check">
        <input
          type="checkbox"
          checked={intent}
          disabled={isDisabled}
          data-worktree-checkbox="true"
          onChange={onToggle}
        />
        <span>{t('New worktree')}</span>
      </label>
    </div>
  );
}

/** The New Task chip's popup: search · branches, then "New branch" ·
 *  "New worktree" · "Clean up". */
function BranchMenuPanel({
  panel,
  panelId,
  position,
  sheet,
  onCreateBranch,
  onEscape,
  ...contents
}: Omit<BranchMenuContentsProps, 'autoFocusSearch' | 'onCreateFromSearch'> & {
  panel: RefObject<HTMLDivElement | null>;
  panelId: string;
  position: CSSProperties;
  /** A phone's bottom sheet (usePhoneSheet) in place of the popup over the chip. */
  sheet: boolean;
  onCreateBranch(): void;
  onEscape(): void;
}) {
  // The menu is sized by its rows (up to 420px), wider than the 280px the
  // placement assumed: pull it back inside the visible viewport once measured.
  // biome-ignore lint/correctness/useExhaustiveDependencies: position is the trigger; the effect reads the DOM it produced
  useLayoutEffect(() => {
    if (!sheet) clampOverlayIntoView(panel.current);
  }, [position, panel, sheet]);
  useOneLineFoot(panel);
  return (
    <div
      ref={panel}
      id={panelId}
      className="branch-menu"
      role="dialog"
      aria-label={t('Branch and worktree')}
      style={sheet ? undefined : position}
      data-phone-sheet={sheet ? 'tall' : undefined}
      onKeyDown={(event) => moveMenuFocus(event, panel.current, onEscape)}
    >
      {sheet && <BranchSheetHead contents={contents} />}
      <BranchMenuContents {...contents} autoFocusSearch={!touchPrimaryPointer()} onCreateFromSearch={onCreateBranch} />
      {!contents.worktreeBound && (
        <BranchWorktreeCheckbox
          intent={contents.intent}
          disabled={contents.busy || Boolean(contents.locked)}
          unavailable={contents.worktreeUnavailable}
          onToggle={contents.onPickWorktree}
        />
      )}
      <BranchMenuFoot contents={contents} pruneAtEnd={!sheet} onCreate={onCreateBranch} />
    </div>
  );
}

/** The composer island's branch tab: the same menu in the island's panel
 *  grammar — a header with the branch chip and close, then the search ·
 *  branches, and a footer with "New branch" · "New worktree" · "Clean up".
 *  A session in its worktree has `worktreeActions` (View changes · Merge ·
 *  Remove) in place of the first two, the first of which takes focus. */
export function BranchIslandPanel({
  panel,
  panelId,
  title,
  meta = '',
  worktreeActions,
  sheet = false,
  onCreateBranch,
  onClose,
  ...contents
}: Omit<BranchMenuContentsProps, 'autoFocusSearch' | 'onCreateFromSearch'> & {
  panel: RefObject<HTMLElement | null>;
  panelId: string;
  /** The header chip: the branch glyph and name. No header without it (a
   *  popup under a row that names the branch). */
  title?: ReactNode;
  /** Hosted as a phone's bottom sheet (BranchTabHost `sheet`): the sheet's head leads it. */
  sheet?: boolean;
  /** The branch's status beside the chip, muted ("Modified 3 · ↑2"). */
  meta?: ReactNode;
  worktreeActions?: ReactNode;
  onCreateBranch(): void;
  /** Collapses the tab (✕, Escape) and hands focus back to the segment. */
  onClose(): void;
}) {
  // Once, when the tab opens.
  // biome-ignore lint/correctness/useExhaustiveDependencies: mount-only focus
  useEffect(() => {
    if (!worktreeActions || touchPrimaryPointer()) return;
    panel.current?.querySelector<HTMLElement>('[data-action-id]:not([aria-disabled="true"])')?.focus();
  }, []);
  useOneLineFoot(panel);
  return (
    <section
      ref={panel}
      id={panelId}
      className="composer-island-panel composer-island-branch-panel"
      aria-label={t('Branch and worktree')}
      data-locked={contents.locked || undefined}
      onKeyDown={(event) => moveMenuFocus(event, panel.current, onClose)}
    >
      {sheet ? (
        <BranchSheetHead contents={contents} />
      ) : (
        title && <IslandPanelHead chip={title} meta={meta} onClose={onClose} />
      )}
      <div className="composer-island-pbody branch-menu-body">
        <BranchMenuContents
          {...contents}
          showGroupCounts={Boolean(title)}
          autoFocusSearch={!touchPrimaryPointer() && !worktreeActions}
          onCreateFromSearch={worktreeActions ? undefined : onCreateBranch}
        />
      </div>
      {!worktreeActions && !contents.worktreeBound && (
        <BranchWorktreeCheckbox
          intent={contents.intent}
          disabled={contents.busy || Boolean(contents.locked)}
          unavailable={contents.worktreeUnavailable}
          onToggle={contents.onPickWorktree}
        />
      )}
      <BranchMenuFoot contents={contents} actions={worktreeActions} pruneAtEnd={!sheet} onCreate={onCreateBranch} />
    </section>
  );
}

/** The session panel's Branch popup: a body portal under its row and as wide
 *  as it, placed again as the window or the row changes. A press or a user
 *  scroll outside it (its row aside) closes it. "Inside" is its React tree,
 *  body-portalled row menus included (they mark the press on its way through
 *  React), and the dialogs it opens over itself. */
export function BranchTabHost({
  anchor,
  sheet = false,
  onClose,
  children,
}: {
  anchor: RefObject<HTMLElement | null>;
  /** A phone's bottom sheet (usePhoneSheet) in place of the popup under the row. */
  sheet?: boolean;
  onClose(): void;
  children: ReactNode;
}) {
  const host = useRef<HTMLDivElement>(null);
  const closeRef = useRef(onClose);
  closeRef.current = onClose;
  const insidePresses = useRef(new WeakSet<Event>());
  const { style } = useAnchoredPlacement({
    anchor,
    panel: host,
    width: 'anchor',
    side: 'below',
    align: 'start',
  });
  useEffect(() => {
    const inside = (target: Node | null) =>
      Boolean(target && (host.current?.contains(target) || anchor.current?.contains(target))) || menuDialog(target);
    const onPointerDown = (event: PointerEvent) => {
      if (insidePresses.current.has(event)) return;
      if (inside(event.target instanceof Node ? event.target : null)) return;
      closeRef.current();
    };
    document.addEventListener('pointerdown', onPointerDown);
    const stopScroll = closeOnUserScroll(() => closeRef.current(), inside);
    return () => {
      document.removeEventListener('pointerdown', onPointerDown);
      stopScroll();
    };
  }, [anchor]);
  return createPortal(
    <div
      ref={host}
      className="branch-tab-host"
      style={sheet ? undefined : style}
      data-phone-sheet={sheet ? 'tall' : undefined}
      onPointerDownCapture={(event) => insidePresses.current.add(event.nativeEvent)}
    >
      {children}
    </div>,
    document.body
  );
}

/** The New Task chip's whole menu: the panel (or the New branch name dialog
 *  in its place) and the uncommitted-files choice. Under the session panel's
 *  Branch row (`hosted`) the panel is that row's popup, as a session's is. */
export function BranchMenuLayer({
  visible,
  hosted = false,
  namingBranch,
  setNamingBranch,
  panelId,
  trigger,
  panel,
  position,
  query,
  setQuery,
  notice,
  setNotice,
  intent,
  base,
  rows,
  worktreeBound,
  actions,
  close,
}: {
  visible: boolean;
  hosted?: boolean;
  namingBranch: boolean;
  setNamingBranch(naming: boolean): void;
  panelId: string;
  trigger: RefObject<HTMLElement | null>;
  panel: RefObject<HTMLDivElement | null>;
  position: CSSProperties;
  query: string;
  setQuery(query: string): void;
  notice: string;
  setNotice(notice: string): void;
  intent: boolean;
  base: string;
  rows: BranchRow[];
  worktreeBound: boolean;
  actions: ReturnType<typeof useBranchMenuActions>;
  close(): void;
}) {
  const { busy, pending, pickWorktree, pickRow, createBranch, carry } = actions;
  const sheet = usePhoneSheet(visible && !namingBranch, close);
  const closeToTrigger = () => {
    close();
    trigger.current?.focus();
  };
  const contents = {
    management: actions.management,
    panelId,
    query,
    onQuery: setQuery,
    notice,
    intent,
    busy,
    worktreeUnavailable: actions.worktreeUnavailable,
    pending,
    base,
    rows,
    worktreeBound,
    onPickWorktree: () => void pickWorktree(),
    onPickRow: pickRow,
    onCreateBranch: () => startNewBranch({ actions, query, setNotice, setNamingBranch }),
  };
  return (
    <>
      {visible &&
        (namingBranch ? (
          <BranchNameDialog
            panelId={panelId}
            anchor={trigger}
            name={query}
            onName={setQuery}
            busy={busy}
            notice={notice}
            onCreate={createBranch}
            onClose={close}
          />
        ) : hosted ? (
          <BranchTabHost anchor={trigger} sheet={sheet} onClose={close}>
            <BranchIslandPanel {...contents} panel={panel} sheet={sheet} onClose={closeToTrigger} />
          </BranchTabHost>
        ) : (
          createPortal(
            <BranchMenuPanel {...contents} panel={panel} position={position} sheet={sheet} onEscape={closeToTrigger} />,
            document.body
          )
        ))}
      {carry && <WorktreeCarryDialog count={carry.count} paths={carry.paths} onChoose={carry.choose} />}
    </>
  );
}
