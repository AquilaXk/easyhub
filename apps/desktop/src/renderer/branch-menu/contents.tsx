import { Check, ChevronDown, ChevronRight, FolderGit2, GitBranch, Plus, Search } from 'lucide-react';
import { type ReactNode, type RefObject, useLayoutEffect, useMemo, useRef, useState } from 'react';

import { BranchRowActions } from '../branch-row-actions';
import { emptyStateHost } from '../empty-state-host';
import { t } from '../i18n';
import { IslandPanelFoot, TidyButton } from '../IslandPanelFoot';
import { PhoneSheetHead } from '../phone-sheet';
import { ProgressSpinner } from '../ProgressSpinner';
import { useSessionTitle } from '../session-glance-store';
import { type BranchGroup, type BranchRow, branchAge, branchMatch, searchedNewBranch } from '../worktree-branch-model';
import type { BranchMenuPending } from './hooks';

/** The last unfiltered list height per island session (useStableMenuList). */
const lastListHeights = new Map<string, number>();

/** A deleted session's remembered list height. */
export function releaseBranchMenuHeights(sessionId: string): void {
  lastListHeights.delete(sessionId);
}

/** Clears all remembered list heights (used by `clearBranchMenuCache`). */
export function clearBranchMenuHeights(): void {
  lastListHeights.clear();
}

export type BranchMenuContentsProps = {
  management?: {
    projectPath: string;
    refresh(): Promise<unknown>;
    prune?(): Promise<void>;
    /** "Clean up" has nothing it could act on (disabled). */
    nothingToClean?: boolean;
  };
  query: string;
  onQuery(query: string): void;
  notice: string;
  intent: boolean;
  busy: boolean;
  /** The folder is not a git repository: "New worktree" is shown disabled. */
  worktreeUnavailable?: boolean;
  /** The chosen transition, marked with a spinner until its result arrives. */
  pending?: BranchMenuPending | null;
  /** No branch list has been read yet (none cached): a subtle loading line. */
  loading?: boolean;
  locked?: boolean;
  base: string;
  rows: BranchRow[];
  worktreeBound: boolean;
  /** Remembers the unfiltered list's height under this key, so a reopened
   *  list starts at it instead of growing as rows arrive. */
  heightKey?: string;
  /** Shows end-aligned group counts (the Composer Island's branch panel). */
  showGroupCounts?: boolean;
  autoFocusSearch: boolean;
  onPickWorktree(): void;
  onPickRow(row: BranchRow): void;
  /** Offered as the list's last row when the search names no branch exactly. */
  onCreateFromSearch?(): void;
};

const GROUP_LABELS: Record<Exclude<BranchGroup, 'current'>, () => string> = {
  worktree: () => t('Worktrees'),
  recent: () => t('Recent'),
  other: () => t('Other branches'),
  external: () => t('Other worktrees'),
};

/** Splits a localized "Other branches: {{count}}" label around its count so
 *  localized count suffixes (e.g. Japanese "3件", Korean "3개", Chinese "3 个")
 *  stay intact while the label and count render in separate aligned spans. */
export function splitOtherBranchesCount(phrase: string, count: number): { label: string; countText: string } {
  const token = String(count);
  const at = phrase.lastIndexOf(token);
  if (at < 0) return { label: phrase, countText: token };
  const label = phrase.slice(0, at).replace(/[\s:\u00a0：]+$/, '');
  const countText = phrase.slice(at).trim();
  return label ? { label, countText } : { label: phrase, countText: token };
}

/** The "other branches" header: collapses and expands the group. */
function OtherBranchesToggle({
  count,
  expanded,
  splitCount = false,
  onToggle,
}: {
  count: number;
  expanded: boolean;
  splitCount?: boolean;
  onToggle(): void;
}) {
  const phrase = t('Other branches: {{count}}', { count });
  const split = splitCount ? splitOtherBranchesCount(phrase, count) : null;
  return (
    <h3 className="branch-menu-label" data-group="other">
      <button
        type="button"
        className="branch-menu-group-toggle"
        aria-expanded={expanded}
        aria-label={split ? phrase : undefined}
        onClick={onToggle}
      >
        {split ? (
          <>
            <span className="branch-menu-group-name" aria-hidden="true">
              {split.label}
            </span>
            {expanded ? <ChevronDown size={12} aria-hidden="true" /> : <ChevronRight size={12} aria-hidden="true" />}
            <span className="branch-menu-group-count" aria-hidden="true">
              {split.countText}
            </span>
          </>
        ) : (
          <>
            {expanded ? <ChevronDown size={12} aria-hidden="true" /> : <ChevronRight size={12} aria-hidden="true" />}
            <span>{phrase}</span>
          </>
        )}
      </button>
    </h3>
  );
}

/** The list is as tall as its rows. Before its rows are read it holds the
 *  height they had the last time it was open under `heightKey` (with none
 *  remembered, the stylesheet's loading height), so the rows land in the
 *  room they will take. While a search narrows it it keeps the height it had
 *  when the search began, so the panel (which grows up from the composer)
 *  never moves the search field under the caret. A row the pointer or focus
 *  is on stays put when rows arrive above it. */
function useStableMenuList(
  list: RefObject<HTMLDivElement | null>,
  rows: BranchRow[],
  query: string,
  heightKey: string,
  expanded: boolean,
  loading: boolean
) {
  // Searching or folding is the user's own change: it drops the row anchor.
  const shape = `${expanded ? '+' : '-'}${query}`;
  const seenShape = useRef(shape);
  const unfiltered = useRef(0);
  const held = useRef(0);
  const anchor = useRef<{ name: string; top: number } | null>(null);
  const rowNodes = () => Array.from(list.current?.querySelectorAll<HTMLElement>('[data-branch]') ?? []);
  const track = () => {
    const active = document.activeElement;
    const node = rowNodes().find((row) => row === active || row.matches(':hover'));
    anchor.current = node?.dataset.branch ? { name: node.dataset.branch, top: node.getBoundingClientRect().top } : null;
  };
  // biome-ignore lint/correctness/useExhaustiveDependencies: rows is the trigger; the effect reads the DOM it produced
  useLayoutEffect(() => {
    const element = list.current;
    if (!element) return;
    if (seenShape.current !== shape) {
      seenShape.current = shape;
      anchor.current = null;
    } else if (anchor.current) {
      const { name, top } = anchor.current;
      const node = rowNodes().find((row) => row.dataset.branch === name);
      const shift = node ? node.getBoundingClientRect().top - top : 0;
      if (shift) element.scrollTop += shift;
    }
    if (query.trim()) {
      // Measured in the render before the first keystroke filtered the rows.
      held.current ||= unfiltered.current;
      element.style.height = held.current ? `${held.current}px` : '';
    } else {
      held.current = 0;
      element.style.height = '';
      const waiting = loading && rows.length === 0;
      const remembered = heightKey ? lastListHeights.get(heightKey) : undefined;
      element.style.minHeight = waiting && remembered ? `${remembered}px` : '';
      unfiltered.current = element.offsetHeight;
      if (heightKey && !waiting && !expanded) lastListHeights.set(heightKey, unfiltered.current);
    }
    track();
  }, [rows, shape, loading]);
  return track;
}

/** What closes a row besides the current branch's check (`tag`: a plain
 *  branch's age, nothing else; the group label says a row is a worktree), and
 *  what is left to the tooltip and description (`detail`: the holding
 *  session's title, an unmanaged worktree's path, the project folder's). */
function rowEnd(row: BranchRow, hasWorktree: boolean, owner: string): { tag: string; detail: string } {
  if (row.mark === 'external') {
    return { tag: '', detail: row.path ? t('Checked out in an unmanaged worktree: {{path}}', { path: row.path }) : '' };
  }
  if (row.mark === 'project') return { tag: '', detail: t('Project folder') };
  if (hasWorktree) return { tag: '', detail: row.mark === 'current' ? '' : owner };
  if (row.mark !== '' || row.committedAt === undefined) return { tag: '', detail: '' };
  return { tag: branchAge(row.committedAt), detail: '' };
}

/** The branch name with the searched text in the accent color. */
function BranchName({ name, query }: { name: string; query: string }) {
  const match = branchMatch(name, query);
  if (!match) return <span>{name}</span>;
  const [start, end] = match;
  return (
    <span>
      {name.slice(0, start)}
      <mark className="branch-menu-match">{name.slice(start, end)}</mark>
      {name.slice(end)}
    </span>
  );
}

function BranchMenuRow({
  row,
  query,
  intent,
  busy,
  pending,
  locked,
  worktreeBound,
  onPick,
}: {
  row: BranchRow;
  query: string;
  intent: boolean;
  busy: boolean;
  /** This row was chosen and its result has not arrived. */
  pending: boolean;
  locked: boolean;
  worktreeBound: boolean;
  onPick(row: BranchRow): void;
}) {
  const hasWorktree =
    (row.mark === 'current' && worktreeBound) || row.mark === 'inUse' || row.mark === 'external' || row.retained;
  // The check marks the selection: the current branch, until the worktree is chosen.
  const selected = row.mark === 'current' && !intent;
  // A holder whose title is not loaded is still named: another session, or this one's retained worktree.
  const owner = useSessionTitle(
    row.sessionId ?? '',
    row.mark === 'inUse' ? t('Another session') : t('Current session')
  );
  const { tag, detail } = rowEnd(row, hasWorktree, owner);
  // Shared and external rows move this session too; only the current row is a no-op.
  const switches = !(row.mark === 'current' && !intent);
  return (
    <button
      type="button"
      className="branch-menu-item"
      data-kind="branch"
      data-branch={row.name}
      data-mark={row.mark || undefined}
      data-pending={pending || undefined}
      // Held only by running work: the row stays readable and says why when pressed.
      data-locked={(locked && switches && !row.disabled && !busy) || undefined}
      aria-disabled={row.disabled || busy || (locked && switches) || undefined}
      title={detail || undefined}
      onClick={() => onPick(row)}
    >
      {pending && <ProgressSpinner size={16} aria-hidden="true" />}
      {!pending && hasWorktree && <FolderGit2 size={16} aria-hidden="true" />}
      {!pending && !hasWorktree && <GitBranch size={16} aria-hidden="true" />}
      <BranchName name={row.name} query={query} />
      {tag && <small>{tag}</small>}
      {selected && <Check size={14} className="branch-menu-check" role="img" aria-label={t('Current')} />}
    </button>
  );
}

/** The menu body both hosts share: the search, an error notice, then the
 *  grouped branches. While `locked` no switch can start. */
export function BranchMenuContents({
  management,
  query,
  onQuery,
  notice,
  intent,
  busy,
  pending = null,
  loading = false,
  locked = false,
  rows,
  worktreeBound,
  heightKey = '',
  showGroupCounts = false,
  autoFocusSearch,
  onPickRow,
  onCreateFromSearch,
}: BranchMenuContentsProps) {
  const switchDisabled = busy || locked;
  const list = useRef<HTMLDivElement>(null);
  const [otherExpanded, setOtherExpanded] = useState(false);
  // The rest of the branches fold away once recent ones can be told apart
  // (the menu carries commit times); a search always lists every hit.
  const collapsible = !query.trim() && rows.some((row) => row.committedAt !== undefined);
  const otherCollapsed = collapsible && !otherExpanded;
  const groupCounts = useMemo(() => {
    const counts: Partial<Record<BranchGroup, number>> = {};
    for (const row of rows) counts[row.group] = (counts[row.group] ?? 0) + 1;
    return counts;
  }, [rows]);
  const otherCount = groupCounts.other ?? 0;
  const toggleOther = () => setOtherExpanded((expanded) => !expanded);
  const track = useStableMenuList(list, rows, query, heightKey, otherExpanded, loading);
  const newName = onCreateFromSearch ? searchedNewBranch(rows, query) : '';
  return (
    <>
      <div className="schedules-search branch-menu-search-frame">
        <Search size={14} aria-hidden="true" />
        <input
          type="search"
          className="branch-menu-search"
          value={query}
          // biome-ignore lint/a11y/noAutofocus: the search field is the point of the opened menu; touch devices are excluded
          autoFocus={autoFocusSearch}
          aria-label={t('Search branches')}
          placeholder={t('Search branches')}
          onChange={(event) => onQuery(event.currentTarget.value)}
        />
      </div>
      {notice && (
        <p className="branch-menu-notice" role="alert">
          {notice}
        </p>
      )}
      <div className="branch-menu-list" ref={list} onScroll={track} onPointerOver={track} onFocusCapture={track}>
        {/* One flat keyed list: a row keeps its element when the group it starts changes. The current branch
            (and the project folder's) leads without a label. */}
        {rows.flatMap((row, index) => {
          if (row.group === 'other' && otherCollapsed) {
            if (rows[index - 1]?.group === 'other') return [];
            return [
              <OtherBranchesToggle
                key="group:other"
                count={otherCount}
                expanded={false}
                splitCount={showGroupCounts}
                onToggle={toggleOther}
              />,
            ];
          }
          const group =
            row.group !== rows[index - 1]?.group &&
            row.group !== 'current' &&
            (row.group === 'other' && collapsible ? (
              <OtherBranchesToggle
                key="group:other"
                count={otherCount}
                expanded
                splitCount={showGroupCounts}
                onToggle={toggleOther}
              />
            ) : (
              <h3 className="branch-menu-label" data-group={row.group} key={`group:${row.group}`}>
                {showGroupCounts ? (
                  <>
                    <span className="branch-menu-group-name">{GROUP_LABELS[row.group]()}</span>
                    <span className="branch-menu-group-count">{groupCounts[row.group] ?? 0}</span>
                  </>
                ) : (
                  GROUP_LABELS[row.group]()
                )}
              </h3>
            ));
          const item = (
            <BranchMenuRow
              key={row.name}
              row={row}
              query={query}
              intent={intent}
              busy={busy}
              pending={pending?.kind === 'branch' && pending.name === row.name}
              locked={locked}
              worktreeBound={worktreeBound}
              onPick={onPickRow}
            />
          );
          const shell = management ? (
            <BranchRowActions
              key={row.name}
              projectPath={management.projectPath}
              branch={row.name}
              locked={locked || busy}
              onChanged={management.refresh}
            >
              {item}
            </BranchRowActions>
          ) : (
            <div className="branch-row-shell" key={row.name}>
              {item}
            </div>
          );
          return group ? [group, shell] : [shell];
        })}
        {newName && (
          <button
            type="button"
            className="branch-menu-item"
            data-kind="create-from-search"
            data-pending={pending?.kind === 'create' || undefined}
            aria-disabled={switchDisabled || undefined}
            onClick={() => {
              if (!switchDisabled) onCreateFromSearch?.();
            }}
          >
            {pending?.kind === 'create' ? (
              <ProgressSpinner size={16} aria-hidden="true" />
            ) : (
              <Plus size={16} aria-hidden="true" />
            )}
            <span>{t('Create branch "{{name}}"', { name: newName })}</span>
          </button>
        )}
        {rows.length === 0 &&
          !newName &&
          (loading ? (
            <p className="branch-menu-empty mx-empty-state" ref={emptyStateHost} data-loading role="status">
              {t('Loading branches…')}
            </p>
          ) : (
            <p className="branch-menu-empty mx-empty-state" ref={emptyStateHost}>
              {t('No matching branches.')}
            </p>
          ))}
      </div>
    </>
  );
}

/** "Clean up" (worktrees): the footer's quiet last button wherever the
 *  folder is a git repository; its summary becomes the menu notice. */
function PruneWorktreesButton({
  busy,
  empty,
  onPrune,
}: {
  busy: boolean;
  /** Nothing to clean: not clickable, the tooltip says so. */
  empty: boolean;
  onPrune(): Promise<void>;
}) {
  return (
    <TidyButton
      className="composer-island-button"
      kind="prune"
      label={t('Clean up')}
      description={
        empty
          ? t('Nothing to clean up.')
          : t('Remove clean, merged worktrees no session keeps, and forget deleted worktree folders')
      }
      disabled={busy || empty}
      onClick={() => void onPrune()}
    />
  );
}

/** "New worktree": the next turn starts on a new branch in its own folder.
 *  Pressed while chosen; not offered to a session already in its worktree;
 *  disabled with the reason as its tooltip outside a git repository. */
function NewWorktreeButton({
  intent,
  pending,
  disabled,
  unavailable = false,
  onPick,
}: {
  intent: boolean;
  pending: boolean;
  disabled: boolean;
  unavailable?: boolean;
  onPick(): void;
}) {
  return (
    <button
      type="button"
      className="composer-island-button"
      data-kind="worktree"
      data-selected={intent || undefined}
      data-pending={pending || undefined}
      aria-pressed={intent}
      aria-disabled={disabled || unavailable || undefined}
      aria-label={t('New worktree')}
      title={unavailable ? t('This folder does not support worktrees.') : t('New branch · separate folder')}
      onClick={onPick}
    >
      {pending ? <ProgressSpinner size={14} aria-hidden="true" /> : <FolderGit2 size={14} aria-hidden="true" />}
      <span>{t('New worktree')}</span>
    </button>
  );
}

/** "New branch": the first footer button in both hosts. */
function CreateBranchButton({
  pending,
  disabled,
  onCreate,
}: {
  pending: boolean;
  disabled: boolean;
  onCreate(): void;
}) {
  return (
    <button
      type="button"
      className="composer-island-button"
      data-kind="create"
      data-pending={pending || undefined}
      aria-disabled={disabled || undefined}
      title={t('New branch')}
      onClick={onCreate}
    >
      {pending ? <ProgressSpinner size={14} aria-hidden="true" /> : <Plus size={14} aria-hidden="true" />}
      <span>{t('New branch')}</span>
    </button>
  );
}

/** The foot under the list, the same in every host: New branch · New worktree
 *  (or a worktree session's `actions`), then Clean up at the end. */
export function BranchMenuFoot({
  contents,
  actions,
  pruneAtEnd = true,
  onCreate,
}: {
  contents: Pick<
    BranchMenuContentsProps,
    'busy' | 'locked' | 'intent' | 'pending' | 'worktreeUnavailable' | 'onPickWorktree' | 'management'
  >;
  actions?: ReactNode;
  /** Clean up ends the foot; a phone sheet holds it in its head instead (BranchSheetHead). */
  pruneAtEnd?: boolean;
  onCreate(): void;
}) {
  const disabled = contents.busy || Boolean(contents.locked);
  const prune = pruneAtEnd ? contents.management?.prune : undefined;
  return (
    <IslandPanelFoot
      className="branch-menu-foot"
      end={
        prune && (
          <PruneWorktreesButton
            busy={contents.busy}
            empty={contents.management?.nothingToClean === true}
            onPrune={prune}
          />
        )
      }
    >
      {actions ?? (
        <>
          <CreateBranchButton pending={contents.pending?.kind === 'create'} disabled={disabled} onCreate={onCreate} />
          <NewWorktreeButton
            intent={contents.intent}
            pending={contents.pending?.kind === 'worktree'}
            disabled={disabled}
            unavailable={contents.worktreeUnavailable}
            onPick={contents.onPickWorktree}
          />
        </>
      )}
    </IslandPanelFoot>
  );
}

/** Keeps the foot on one line at any width: a label the line cannot hold
 *  gives way to its icon (the button's tooltip and name keep the words),
 *  Clean up's first, then the widest. */
export function useOneLineFoot(panel: RefObject<HTMLElement | null>) {
  useLayoutEffect(() => {
    const foot = panel.current?.querySelector<HTMLElement>('.branch-menu-foot');
    if (!foot) return undefined;
    const fit = () => {
      const buttons = Array.from(foot.querySelectorAll<HTMLElement>('button'));
      for (const button of buttons) delete button.dataset.iconOnly;
      if (foot.scrollWidth <= foot.clientWidth) return;
      const widths = new Map(buttons.map((button) => [button, button.offsetWidth]));
      const order = buttons.sort(
        (a, b) =>
          Number(b.dataset.kind === 'prune') - Number(a.dataset.kind === 'prune') ||
          (widths.get(b) ?? 0) - (widths.get(a) ?? 0)
      );
      for (const button of order) {
        if (foot.scrollWidth <= foot.clientWidth) break;
        button.dataset.iconOnly = '';
      }
    };
    fit();
    const observer = new ResizeObserver(fit);
    observer.observe(foot);
    return () => observer.disconnect();
  });
}

/** A phone's branch sheet leads with its name and holds Clean up at the head's end, leaving the foot to the two ways
 *  to start a branch. */
export function BranchSheetHead({ contents }: { contents: Pick<BranchMenuContentsProps, 'busy' | 'management'> }) {
  const prune = contents.management?.prune;
  return (
    <PhoneSheetHead title={t('Select branch')}>
      {prune && (
        <PruneWorktreesButton
          busy={contents.busy}
          empty={contents.management?.nothingToClean === true}
          onPrune={prune}
        />
      )}
    </PhoneSheetHead>
  );
}

/** Menu keyboard: Escape closes, the arrow keys cycle through the search
 *  field and the enabled items. */
export function moveMenuFocus(event: React.KeyboardEvent, panel: HTMLElement | null, onEscape: () => void) {
  if (event.key === 'Escape') {
    event.preventDefault();
    onEscape();
    return;
  }
  if (event.key !== 'ArrowDown' && event.key !== 'ArrowUp') return;
  const stops = Array.from(
    panel?.querySelectorAll<HTMLElement>(
      ':is(input:not([type="checkbox"]), .branch-menu-item, .branch-menu-group-toggle, .branch-menu-foot button):not([aria-disabled="true"])'
    ) ?? []
  );
  const index = stops.indexOf(document.activeElement as HTMLElement);
  const next = stops[(index + (event.key === 'ArrowDown' ? 1 : -1) + stops.length) % stops.length];
  event.preventDefault();
  next?.focus();
}
