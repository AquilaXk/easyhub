import { useEffect, type RefObject } from 'react';
import type { EditorFileLoad } from './editor-file-loader';
import { startEditorDiskWatch } from './editor-disk-watch';
import { fileAccessError } from './editor-pane-session-errors';
import type { ScreenNotice } from './ErrorNotice';

/** Grace window (ms) after our own save finishes during which delayed OS watch events for that save do not trigger a reload. */
export const EDITOR_SELF_SAVE_WATCH_GRACE_MS = 750;
/** Tolerance (ms) for filesystem mtime rounding (FAT/NTFS/APFS) on self-initiated saves. */
const SELF_SAVE_MTIME_TOLERANCE_MS = 1_500;

/**
 * Decides whether a disk-watch notification is an echo of our own in-flight or just-completed save.
 * Returning true prevents safe saves from triggering a destructive reload or false disk-changed banner.
 */
export function shouldIgnoreSelfSaveWatchEvent(params: {
  saving: boolean;
  lastSelfSaveAt: number;
  now: number;
  infoMtimeMs: number;
  savedMtimeMs: number;
}): boolean {
  if (params.saving) return true;
  if (params.infoMtimeMs <= params.savedMtimeMs) return true;
  if (
    params.lastSelfSaveAt > 0 &&
    params.now - params.lastSelfSaveAt <= EDITOR_SELF_SAVE_WATCH_GRACE_MS &&
    params.infoMtimeMs - params.savedMtimeMs <= SELF_SAVE_MTIME_TOLERANCE_MS
  ) {
    return true;
  }
  return false;
}

/** While the tab is active, a newer mtime on disk reloads a clean buffer and
 *  flags a dirty one as changed on disk. Binary and oversized files are
 *  skipped. Self-initiated saves are suppressed so saving stays reload-free. */
export function useEditorDiskWatch({
  api,
  projectPath,
  relPath,
  accessToken,
  active,
  load,
  readModel,
  savedMtime,
  savedText,
  savingRef,
  lastSelfSaveAtRef,
  held,
  reload,
  setDiskChanged,
  setSaveError,
}: {
  api: typeof window.easyhubDesktop;
  projectPath: string;
  relPath: string;
  accessToken?: string;
  active: boolean;
  load: EditorFileLoad | null;
  readModel: () => import('monaco-editor').editor.ITextModel | null;
  savedMtime: RefObject<number>;
  savedText: RefObject<string>;
  /** True while our own writeProjectFile call is in flight. */
  savingRef?: RefObject<boolean>;
  /** Timestamp (Date.now()) when our own save last completed. */
  lastSelfSaveAtRef?: RefObject<number>;
  /** Whether an edit the model lacks is held (Rich): unsaved like a dirty
   *  model, so it must not be reloaded over. */
  held?: RefObject<boolean>;
  reload: () => void;
  setDiskChanged: (changed: boolean) => void;
  setSaveError: (notice: ScreenNotice) => void;
}) {
  // biome-ignore lint/correctness/useExhaustiveDependencies: api is the window bridge, re-read each render and kept as a dependency so a re-installed bridge restarts the watch.
  useEffect(() => {
    if (!active || !load || load.binary || load.tooLarge) return undefined;
    return startEditorDiskWatch(
      api,
      projectPath,
      relPath,
      () => {
        if (document.body.dataset.tabDragging || savingRef?.current) return;
        void api
          ?.statProjectFile?.(projectPath, relPath, accessToken)
          .then((info) => {
            if (!info) return;
            if (
              shouldIgnoreSelfSaveWatchEvent({
                saving: Boolean(savingRef?.current),
                lastSelfSaveAt: lastSelfSaveAtRef?.current ?? 0,
                now: Date.now(),
                infoMtimeMs: info.mtimeMs,
                savedMtimeMs: savedMtime.current,
              })
            ) {
              return;
            }
            const model = readModel();
            const isDirty = Boolean(held?.current) || (model ? model.getValue() !== savedText.current : false);
            if (isDirty) setDiskChanged(true);
            else reload();
          })
          .catch((reason) => {
            if (savingRef?.current || !readModel()) return;
            setDiskChanged(true);
            setSaveError(fileAccessError(reason));
          });
      },
      { checkOnStart: true }
    );
  }, [accessToken, active, api, readModel, load, projectPath, relPath, reload]);
}
