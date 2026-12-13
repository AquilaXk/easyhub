import { useCallback, useEffect, useState } from 'react';

import type { DesktopSessionSummary } from '../../shared/contract';
import { restoreAgent } from '../agent-profile-actions';
import { confirmAction } from '../app-confirm';
import { t } from '../i18n';
import type { useSessionAttentionIndex } from '../session-attention-index';
import { permanentBotDeleteMessage, sessionLabel } from '../session-sidebar-rows';
import { useStableEvent } from '../use-stable-event';

/** The "work in progress" confirmation: archiving or deleting a busy session
 *  waits for it; `run` is the action the confirm button performs. */
export interface BusyPrompt {
  kind: 'archive' | 'delete';
  count: number;
  name: string;
  run(): void;
}
export type BusyGuard = (
  kind: BusyPrompt['kind'],
  ids: readonly string[],
  run: () => void,
  confirmedRun?: () => void
) => void;

export function busyPromptOptions(prompt: BusyPrompt) {
  const archive = prompt.kind === 'archive';
  const many = prompt.count > 1;
  const name = prompt.name;
  const total = prompt.count;
  let description: string;
  if (archive) {
    description = many
      ? t(
          '{{total}} of these sessions have work in progress. Archiving hides them, but does not stop the running work.',
          {
            total,
          }
        )
      : t('"{{name}}" has work in progress. Archiving hides it, but does not stop the running work.', { name });
  } else {
    description = many
      ? t('{{total}} of these sessions have work in progress. Deleting stops the running work and removes them.', {
          total,
        })
      : t('"{{name}}" has work in progress. Deleting stops the running work and removes the session.', { name });
  }
  return {
    title: t('This session has work in progress'),
    description,
    confirmLabel: archive ? t('Archive') : t('Delete'),
    danger: !archive,
    onConfirm: prompt.run,
  };
}

/** Inline rename and delete-confirmation state of the session rows. */
export function useSessionEditor(
  sessions: readonly DesktopSessionSummary[],
  onRenameSession: (sessionId: string, title: string) => Promise<void>
) {
  const [editingSessionId, setEditingSessionId] = useState('');
  const [sessionTitleDraft, setSessionTitleDraft] = useState('');
  const [sessionTitleInvalid, setSessionTitleInvalid] = useState(false);
  const [confirmingSessionId, setConfirmingSessionId] = useState('');
  const [deletingSessionId, setDeletingSessionId] = useState('');
  const openSessionEditor = useCallback((session: DesktopSessionSummary) => {
    setConfirmingSessionId('');
    setEditingSessionId(session.id);
    setSessionTitleDraft(sessionLabel(session));
    setSessionTitleInvalid(false);
  }, []);
  const closeSessionEditor = useCallback(() => {
    setEditingSessionId('');
    setSessionTitleDraft('');
    setSessionTitleInvalid(false);
  }, []);
  const commitSessionEditor = useCallback(
    (session: DesktopSessionSummary, fromBlur = false) => {
      const title = sessionTitleDraft.trim();
      if (!title) {
        setSessionTitleInvalid(true);
        if (fromBlur) closeSessionEditor();
        return;
      }
      closeSessionEditor();
      if (title === sessionLabel(session)) return;
      void onRenameSession(session.id, title);
    },
    [closeSessionEditor, onRenameSession, sessionTitleDraft]
  );
  useEffect(() => {
    if (confirmingSessionId && !sessions.some((session) => session.id === confirmingSessionId)) {
      setConfirmingSessionId('');
    }
  }, [confirmingSessionId, sessions]);
  return {
    editingRowKey: editingSessionId,
    editingSessionId,
    sessionTitleDraft,
    setSessionTitleDraft,
    sessionTitleInvalid,
    confirmingSessionId,
    setConfirmingSessionId,
    deletingSessionId,
    setDeletingSessionId,
    openSessionEditor,
    closeSessionEditor,
    commitSessionEditor,
  };
}

/** Archive and delete, guarded: a busy session asks first (the prompt state),
 *  a deleted bot's archived chat restores or goes for good with its bot. */
export function useBusyGuardedActions({
  sessions,
  workingSessionIds,
  attentionIndex,
  editor,
  onArchiveSession,
  onDeleteSession,
}: {
  sessions: readonly DesktopSessionSummary[];
  workingSessionIds: ReadonlySet<string> | undefined;
  attentionIndex: ReturnType<typeof useSessionAttentionIndex>;
  editor: ReturnType<typeof useSessionEditor>;
  onArchiveSession(sessionId: string, archived: boolean): Promise<void>;
  onDeleteSession(sessionId: string): Promise<void>;
}) {
  // Busy = the same signals the row status shows: a running turn, a turn
  // waiting on the user, or a session waiting on background work.
  const isBusy = (sessionId: string) =>
    workingSessionIds?.has(sessionId) === true ||
    attentionIndex.needsUser.has(sessionId) ||
    attentionIndex.waiting.has(sessionId);
  const [busyPrompt, setBusyPrompt] = useState<BusyPrompt | null>(null);
  const guardBusy = useStableEvent<Parameters<BusyGuard>, void>((kind, ids, run, confirmedRun = run) => {
    const busyIds = ids.filter(isBusy);
    if (busyIds.length === 0) {
      run();
      return;
    }
    const first = sessions.find((session) => session.id === busyIds[0]);
    setBusyPrompt({ kind, count: busyIds.length, name: first ? sessionLabel(first) : '', run: confirmedRun });
  });
  const archiveSession = useStableEvent((sessionId: string, archived: boolean) => {
    // Restoring a deleted bot's archived chat restores the bot; the host
    // brings its chat back out of 보관됨.
    const row = archived ? undefined : sessions.find((session) => session.id === sessionId);
    if (row?.agentDeleted === true && row.agentHome) {
      return restoreAgent({}, row.agentHome, sessionLabel(row)).then(() => undefined);
    }
    if (!archived || !isBusy(sessionId)) return onArchiveSession(sessionId, archived);
    guardBusy('archive', [sessionId], () => void onArchiveSession(sessionId, true).catch(() => {}));
    return Promise.resolve();
  });
  // Idle: arm the row's inline confirm. Busy: the dialog is the confirmation.
  const requestDelete = useStableEvent((sessionId: string) => {
    // A deleted bot's archived chat goes for good with the bot: asked in plain words.
    const row = sessions.find((session) => session.id === sessionId);
    if (row?.agentDeleted === true) {
      void confirmAction(permanentBotDeleteMessage(sessionLabel(row)), {
        key: `bot-delete-forever:${sessionId}`,
        danger: true,
        confirmLabel: t('Delete'),
      }).then((approved) => {
        if (approved) return onDeleteSession(sessionId).catch(() => {});
      });
      return;
    }
    guardBusy(
      'delete',
      [sessionId],
      () => editor.setConfirmingSessionId(sessionId),
      () => void onDeleteSession(sessionId).catch(() => {})
    );
  });
  return { busyPrompt, setBusyPrompt, guardBusy, archiveSession, requestDelete };
}

/** Bulk archive/restore/delete over a list of rows; one bulk action at a time.
 *  A restore goes through `restoreSession`, the row's own restore (a deleted
 *  bot's chat comes back with its bot); archiving asks about busy sessions
 *  once for the whole batch, then archives each plainly. */
export function useBulkArchiveActions(
  archivedRows: readonly DesktopSessionSummary[],
  onArchiveSession: (sessionId: string, archived: boolean) => Promise<void>,
  restoreSession: (sessionId: string, archived: false) => Promise<void>,
  onDeleteSession: (sessionId: string) => Promise<void>,
  guardBusy: BusyGuard
) {
  const [bulkAction, setBulkAction] = useState<'' | 'archive-recent' | 'restore' | 'delete'>('');
  const updateSessionArchives = useCallback(
    async (action: 'archive-recent' | 'restore', targets: readonly DesktopSessionSummary[], archived: boolean) => {
      if (bulkAction || targets.length === 0) return;
      const run = async () => {
        setBulkAction(action);
        try {
          await Promise.all(
            targets.map(async (session) => {
              try {
                await (archived ? onArchiveSession(session.id, true) : restoreSession(session.id, false));
              } catch {
                // The row-level action restores failures; continue with the rest.
              }
            })
          );
        } finally {
          setBulkAction('');
        }
      };
      if (archived)
        guardBusy(
          'archive',
          targets.map((session) => session.id),
          () => void run()
        );
      else await run();
    },
    [bulkAction, guardBusy, onArchiveSession, restoreSession]
  );
  const deleteAllArchived = useCallback(async () => {
    if (bulkAction || archivedRows.length === 0) return;
    const run = async () => {
      setBulkAction('delete');
      try {
        for (const session of archivedRows) {
          try {
            await onDeleteSession(session.id);
          } catch {
            // Failed rows stay archived; continue deleting the remaining rows.
          }
        }
      } finally {
        setBulkAction('');
      }
    };
    guardBusy(
      'delete',
      archivedRows.map((session) => session.id),
      () => void run()
    );
  }, [bulkAction, archivedRows, guardBusy, onDeleteSession]);
  return { bulkAction, updateSessionArchives, deleteAllArchived };
}
