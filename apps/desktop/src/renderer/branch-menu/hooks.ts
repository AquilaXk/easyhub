import { type CSSProperties, type RefObject, useCallback, useEffect, useMemo, useRef, useState } from 'react';

import type { DesktopBranchMenu } from '../../shared/contract';
import { confirmAction } from '../app-confirm';
import { t } from '../i18n';
import { useMobileBack } from '../mobile-back';
import { useSurfaceActive } from '../surface-activity';
import {
  type BranchRow,
  branchMenuPosition,
  chooseWorktreeIntent,
  invokeWorktree,
  largeRepoPrompt,
  nothingToCleanUp,
  pruneReportText,
  setBranchIntent,
  sharedCleanupPreview,
  worktreeFailure,
  worktreeFailureText,
} from '../worktree-branch-model';

export type CarryChoice = 'leave' | 'carry';

/** The transition the user just chose: the "Worktree" item, a branch row
 *  (`name`) or "New branch" (`name`, the created branch). */
export type BranchMenuPending = { kind: 'worktree' | 'branch' | 'create'; name?: string; move: boolean };

/** A dialog the open menu put over itself (the uncommitted-files choice, a row
 *  action's confirmation, the row menu): a press there is not outside it. */
export function menuDialog(target: Node | null): boolean {
  return (
    (target as Element | null)?.closest?.('.worktree-carry-dialog, .settings-confirm-layer, .dock-scm-context-menu') !=
    null
  );
}

/** Open state and placement of the portal menu: it follows resize and
 *  scroll, and closes on an outside pointer, mobile back, a surface switch
 *  or when the host is disabled. While `modal` (a dialog over the menu) the
 *  dialog owns dismissal. */
export function useBranchMenuOverlay(disabled: boolean, modal: boolean) {
  const [open, setOpen] = useState(false);
  const [placement, setPlacement] = useState<CSSProperties>({});
  const root = useRef<HTMLElement | null>(null);
  const panel = useRef<HTMLDivElement>(null);
  const surfaceActive = useSurfaceActive();
  const visible = open && surfaceActive;

  const place = useCallback(() => {
    if (root.current) setPlacement(branchMenuPosition(root.current));
  }, []);
  const close = useCallback(() => setOpen(false), []);
  useMobileBack(visible && !modal, close);
  useEffect(() => {
    if (!surfaceActive && open) setOpen(false);
  }, [open, surfaceActive]);
  useEffect(() => {
    if (disabled) setOpen(false);
  }, [disabled]);
  useEffect(() => {
    if (!visible) return undefined;
    const outside = (event: PointerEvent) => {
      if (modal) return;
      const target = event.target as Node | null;
      if (root.current?.contains(target) || panel.current?.contains(target) || menuDialog(target)) return;
      setOpen(false);
    };
    window.addEventListener('resize', place);
    window.addEventListener('scroll', place, true);
    document.addEventListener('pointerdown', outside, true);
    return () => {
      window.removeEventListener('resize', place);
      window.removeEventListener('scroll', place, true);
      document.removeEventListener('pointerdown', outside, true);
    };
  }, [modal, place, visible]);

  /** Places the menu at the anchor's current spot (before it opens). */
  const measure = () => (root.current ? branchMenuPosition(root.current) : {});
  /** Opens the menu again at the anchor (a refusal after a dialog that closed it). */
  const reopen = () => {
    setPlacement(measure());
    setOpen(true);
  };
  return {
    open,
    setOpen,
    visible,
    close,
    reopen,
    position: placement,
    setPosition: setPlacement,
    measure,
    root,
    panel,
  };
}

function useWorktreeCleanupPreview(menu: DesktopBranchMenu | null, menuOpen: boolean, sessionId: string) {
  // Whether "Clean up" has anything to act on (a cheap read, no git checks):
  // unknown (loading, failed) keeps the button usable. Read when the menu
  // opens, again when a menu read changes what it depends on, and after a prune.
  const repoCommonDir = menu?.workspace.repoCommonDir;
  const [cleanup, setCleanup] = useState<{ repoCommonDir: string; empty: boolean } | null>(null);
  const cleanupRead = useRef(0);
  const readCleanup = useCallback(async () => {
    const id = ++cleanupRead.current;
    // A new request makes the answer unknown (usable) until it arrives.
    setCleanup(null);
    if (!repoCommonDir) return;
    const empty = await sharedCleanupPreview(repoCommonDir, () =>
      invokeWorktree('previewWorktreeCleanup', [{ repoCommonDir }], sessionId)
    )
      .then(nothingToCleanUp)
      .catch(() => false);
    if (id === cleanupRead.current) setCleanup({ repoCommonDir, empty });
  }, [repoCommonDir, sessionId]);
  // What the preview depends on: the repository's branches and who holds them.
  // Each menu read (one per turn start and end while the menu is open) is a
  // fresh object, so the preview follows its content, not its identity.
  const branches = menu?.branches;
  const occupancy = menu?.occupancy;
  const retained = menu?.retainedWorktree;
  const menuRead = useMemo(
    () => JSON.stringify([branches ?? null, occupancy ?? null, retained ?? null]),
    [branches, occupancy, retained]
  );
  // Only an open menu shows the button the answer decides: a closed one (a composer per running session, each re-reading
  // its menu on every turn) asked the runtime for a repository scan it never displayed.
  // biome-ignore lint/correctness/useExhaustiveDependencies: menuRead is the deliberate re-read trigger
  useEffect(() => {
    if (menuOpen) void readCleanup();
  }, [readCleanup, menuRead, menuOpen]);
  return {
    repoCommonDir,
    nothingToClean: cleanup?.repoCommonDir === repoCommonDir && cleanup?.empty === true,
    readCleanup,
  };
}

/** The menu's actions: "Worktree", a branch row and "New branch", each one
 *  runtime transition whose failure becomes the menu notice. A session's
 *  "Worktree" creates and enters the worktree now; uncommitted project-folder
 *  files first ask whether they stay or move (`carry`). While `locked` (work
 *  is running) no transition starts. */
export function useBranchMenuActions({
  draft,
  intent,
  intentKey,
  sessionId,
  projectPath,
  menu,
  query,
  locked = false,
  menuOpen,
  load,
  setNotice,
  close,
  reopen,
  trigger,
}: {
  draft: boolean;
  intent: boolean;
  intentKey: string;
  sessionId: string;
  projectPath: string;
  menu: DesktopBranchMenu | null;
  query: string;
  locked?: boolean;
  /** The menu is shown: the "Clean up" button's preview is read only then. */
  menuOpen: boolean;
  load(): Promise<unknown>;
  setNotice(notice: string): void;
  close(): void;
  /** Opens the menu again so a refusal after the uncommitted-files choice
   *  (which closed it) shows as its notice. */
  reopen(): void;
  trigger: RefObject<HTMLElement | null>;
}) {
  const [busy, setBusy] = useState(false);
  const [pending, setPending] = useState<BranchMenuPending | null>(null);
  const [carry, setCarry] = useState<{
    count: number;
    paths: string[];
    resolve(choice: CarryChoice | null): void;
  } | null>(null);

  const perform = async (
    call: (extra: { confirmLarge?: true; carryChanges?: CarryChoice }) => Promise<unknown>,
    { checkout = false, mark }: { checkout?: boolean; mark: BranchMenuPending }
  ): Promise<boolean> => {
    setBusy(true);
    setPending(mark);
    setNotice('');
    let extra: { confirmLarge?: true; carryChanges?: CarryChoice } = {};
    try {
      for (;;) {
        try {
          await call(extra);
          return true;
        } catch (reason) {
          const failure = worktreeFailure(reason);
          if (failure.code === 'WORKTREE_LARGE_REPO_CONFIRM' && !extra.confirmLarge) {
            if (!(await confirmAction(largeRepoPrompt(failure)))) return false;
            extra = { ...extra, confirmLarge: true };
            continue;
          }
          if (failure.code === 'WORKTREE_DIRTY_CHOICE' && !extra.carryChanges) {
            const paths = Array.isArray(failure.details.paths) ? failure.details.paths.map(String) : [];
            const count = Number(failure.details.count) || paths.length;
            // The choice is a dialog of its own, like the confirm popups: the
            // menu closes first so nothing of it is drawn over the dialog.
            close();
            // Nothing runs while the user decides.
            setPending(null);
            const choice = await new Promise<CarryChoice | null>((resolve) => setCarry({ count, paths, resolve }));
            setCarry(null);
            if (!choice) return false;
            setPending(mark);
            extra = { ...extra, carryChanges: choice };
            continue;
          }
          throw reason;
        }
      }
    } catch (reason) {
      const failure = worktreeFailure(reason);
      setNotice(worktreeFailureText(failure, { checkout, carry: extra.carryChanges === 'carry' }));
      // The uncommitted-files choice closed the menu: bring it back for the notice.
      if (extra.carryChanges) reopen();
      if (failure.code === 'WORKTREE_REVISION_CONFLICT' || failure.code === 'WORKTREE_MISSING') void load();
      return false;
    } finally {
      setBusy(false);
    }
  };

  const finish = async (ok: boolean) => {
    if (!ok) return;
    close();
    await load();
    queueMicrotask(() => trigger.current?.focus());
  };
  /** One transition and its read-back: the mark stays until the new state is
   *  read (a move shows as pending until the workspace has switched). */
  const transition = async (...args: Parameters<typeof perform>): Promise<boolean> => {
    try {
      const ok = await perform(...args);
      await finish(ok);
      return ok;
    } finally {
      setPending(null);
    }
  };

  const revision = menu?.workspace.revision;
  // A folder that is not a git repository has no worktree to offer.
  const worktreeUnavailable = Boolean(menu) && !menu?.workspace.repoCommonDir;
  const pickWorktree = async () => {
    if (!menu || worktreeUnavailable || busy || locked) return;
    if (draft) {
      chooseWorktreeIntent(intentKey, !intent);
      close();
      return;
    }
    if (menu.workspace.worktreeId) {
      close();
      return;
    }
    await transition(
      (extra) =>
        invokeWorktree('requestWorktree', [{ expectedRevision: revision, provision: true, ...extra }], sessionId),
      { mark: { kind: 'worktree', move: true } }
    );
  };
  // A draft only records intent. Its first send resolves a branch checkout;
  // existing sessions move through the idle-only workspace transition.
  const selectBranch = async (branch: string, create: boolean) => {
    if (draft) {
      setBranchIntent(intentKey, branch, create);
      close();
      queueMicrotask(() => trigger.current?.focus());
      return;
    }
    const createFlag = create ? { create: true } : {};
    const ok = await perform(
      (extra) =>
        invokeWorktree('selectBranch', [{ branch, ...createFlag, expectedRevision: revision, ...extra }], sessionId),
      { checkout: true, mark: { kind: create ? 'create' : 'branch', name: branch, move: false } }
    );
    try {
      await finish(ok);
    } finally {
      setPending(null);
    }
  };
  const pickRow = (row: BranchRow) => {
    if (busy || row.disabled) return;
    if (row.mark === 'current' && !intent) {
      close();
      return;
    }
    if (locked) {
      setNotice(t("Can't switch while work is running"));
      return;
    }
    void selectBranch(row.name, false);
  };
  const createBranch = () => {
    if (busy || locked) return;
    const name = query.trim();
    if (name) void selectBranch(name, true);
  };

  const { repoCommonDir, nothingToClean, readCleanup } = useWorktreeCleanupPreview(menu, menuOpen, sessionId);

  /** "Clean up": the manual prune (clean, merged worktrees no session keeps;
   *  registrations whose folder is gone), its summary as the notice, then a
   *  fresh read. Unmanaged worktrees with work in them are never touched. */
  const prune = async () => {
    if (busy) return;
    setBusy(true);
    setNotice('');
    try {
      setNotice(pruneReportText(await invokeWorktree('pruneWorktrees', [{ repoCommonDir }], sessionId)));
      await Promise.all([load(), readCleanup()]);
    } catch (reason) {
      setNotice(worktreeFailureText(worktreeFailure(reason)));
    } finally {
      setBusy(false);
    }
  };

  return {
    // "Clean up worktrees" wherever the folder is a git repository (worktrees are possible).
    management: {
      projectPath,
      refresh: load,
      ...(repoCommonDir ? { prune, nothingToClean } : {}),
    },
    busy,
    pending,
    worktreeUnavailable,
    pickWorktree,
    pickRow,
    createBranch,
    carry: carry ? { count: carry.count, paths: carry.paths, choose: carry.resolve } : null,
  };
}

/** "New branch": creates the searched name at once, else asks for a name.
 *  Nothing starts while a transition runs or work is running. */
export function startNewBranch({
  actions,
  query,
  locked = false,
  setNotice,
  setNamingBranch,
}: {
  actions: ReturnType<typeof useBranchMenuActions>;
  query: string;
  locked?: boolean;
  setNotice(notice: string): void;
  setNamingBranch(naming: boolean): void;
}): void {
  if (actions.busy || locked) return;
  if (query.trim()) actions.createBranch();
  else {
    setNotice('');
    setNamingBranch(true);
  }
}
