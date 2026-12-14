import { app, type BrowserWindow, ipcMain, Notification } from 'electron';
import type { DesktopAgentPoolRow, DesktopSessionSummary } from '../../shared/contract';
import { DESKTOP_IPC } from '../../shared/contract';
import { setBrowserApprovalHooks } from '../browser/approval-dialog';
import { createBrowserApprovalGrants } from '../browser/approval-grants';
import { approvalSurfaceSessionId, createApprovalRequesterResolver } from '../browser/approval-requester';
import type { BrowserHost } from '../browser/host-types';
import type { DesktopConnection } from '../connections';
import { boundedNotification } from '../connections/server-notifier';
import type { DesktopDiagnostics } from '../desktop-diagnostics';
import { readHostWindowDisplayPreferences } from '../host-display-preferences';
import { notifyHostListsChanged } from '../host-lists-changed';
import { nativeT } from '../native-i18n';
import type { MacNotificationPanelManager } from '../macos-notification-panel';
import { decideNotification, type NotificationConversation } from '../notification-decision';
import { activateDesktopWindow, openDesktopNotificationSession, retainNotification } from '../notification-window';
import type { ProtocolConnection } from '../protocol/connection';
import type { createLocalHostRole } from '../protocol/desktop-host-wiring';
import { createOpenRequestedHandler } from '../protocol/open-requested';
import { releaseDeletedSession } from '../session-release';
import { endSessionRuntime } from '../session-runtime-end';
import { createTakeoverFeed } from '../takeover-feed';
import type { DesktopVisualize } from '../visualize/host';

export function configureBrowserApprovalHooks(options: {
  localService: DesktopConnection['client'];
  approvalSources: {
    sessions: () => readonly DesktopSessionSummary[];
    agentPool: () => readonly DesktopAgentPoolRow[];
  };
  nativeSessionTitleLabels: () => { image: string; video: string; file: string };
  getHostRole: () => ReturnType<typeof createLocalHostRole>;
  pcNotificationView: () => Omit<
    Parameters<typeof decideNotification>[0],
    'event' | 'conversation' | 'now' | 'foreground'
  >;
  notificationConversation: (sessionId: string) => NotificationConversation;
  getDiagnostics: () => DesktopDiagnostics | null;
  trayIconPath: () => string | null;
  liveNotifications: Set<unknown>;
  playNotificationSound: (volume?: number, options?: { ok?: boolean }) => Promise<string>;
  getMacNotificationPanel?: () => MacNotificationPanelManager | null;
  useMacNotificationPanel?: () => boolean;
}): void {
  const browserApprovalGrants = createBrowserApprovalGrants(options.localService);
  setBrowserApprovalHooks({
    resolveRequester: createApprovalRequesterResolver({
      ...options.approvalSources,
      listAgents: browserApprovalGrants.listAgents,
      titleLabels: options.nativeSessionTitleLabels,
      leadName: () => nativeT('Lead'),
    }),
    isAllowed: browserApprovalGrants.isAllowed,
    isBlocked: browserApprovalGrants.isBlocked,
    allowAllActions: browserApprovalGrants.allowsAllActions,
    remember: async (agentId, actions) => {
      await browserApprovalGrants.remember(agentId, actions);
      void options.localService.invokeDesktopOperation('notifySettingsChanged', ['permissions']).catch(() => {});
    },
    audit: browserApprovalGrants.audit,
    downloadsDir: () => app.getPath('downloads'),
    surfaceSessionId: (sessionId) => approvalSurfaceSessionId(sessionId, options.approvalSources),
    // These Electron dialogs are not core requests. Paired phones get only their waiting session ids.
    onPendingSessions: (sessionIds) => options.getHostRole().host.reports.browserApprovalSessions(sessionIds),
    notify: (window, { sessionId, name }) => {
      const useCustomMacPanel = options.useMacNotificationPanel?.() === true;
      if (!useCustomMacPanel && !Notification.isSupported()) return;
      const target = sessionId ? approvalSurfaceSessionId(sessionId, options.approvalSources) : '';
      // Raised only while EasyHub is in the background: nothing is on screen.
      const decision = decideNotification({
        ...options.pcNotificationView(),
        event: 'approval',
        conversation: options.notificationConversation(target),
        now: Date.now(),
        foreground: false,
      });
      if (!decision.notify) {
        options.getDiagnostics()?.write('browser-approval-notification-suppressed', {
          sessionId: target,
          reason: decision.reason,
        });
        return;
      }
      const content = boundedNotification({
        title: name ? `${name} · ${nativeT('Browser Use approval')}` : nativeT('Browser Use approval'),
        body: nativeT('A tool is waiting for your approval.'),
      });
      const panel = useCustomMacPanel ? options.getMacNotificationPanel?.() : null;
      const notification = panel
        ? panel.createNotification(content)
        : new Notification({
            ...content,
            ...(process.platform === 'win32' ? {} : { icon: options.trayIconPath() ?? undefined }),
            silent: process.platform === 'win32',
          });
      retainNotification(options.liveNotifications, notification);
      notification.on('click', () => {
        if (!target || !openDesktopNotificationSession(window, target)) activateDesktopWindow(window);
      });
      try {
        notification.show();
      } catch (error) {
        options.liveNotifications.delete(notification);
        throw error;
      }
      if (process.platform === 'win32' || panel)
        void options.playNotificationSound(undefined, { ok: true }).catch(() => undefined);
    },
  });
}

export function wireLocalProtocolEvents(options: {
  localProtocol: ProtocolConnection;
  publishWindowFocus: () => void;
  getMainWindow: () => BrowserWindow | null;
  getBrowserHost: () => BrowserHost | null;
  visualize: DesktopVisualize;
  onTakeoverState: (update: Parameters<Parameters<typeof createTakeoverFeed>[0]>[0]) => void;
  getDiagnostics: () => DesktopDiagnostics | null;
}): void {
  const {
    localProtocol,
    publishWindowFocus,
    getMainWindow,
    getBrowserHost,
    visualize,
    onTakeoverState,
    getDiagnostics,
  } = options;
  // Each host connection starts with nothing reported: the current windows once now and again whenever the link comes up.
  publishWindowFocus();
  localProtocol.onEvent((event) => {
    if (event.type === 'status' && (event as { status: { state: string } }).status.state === 'ready')
      publishWindowFocus();
  });
  // A window's painted sessions changed (the per-window listener of ipc.ts stores them first).
  ipcMain.on(DESKTOP_IPC.reportScreenSessions, () => setImmediate(publishWindowFocus));
  // Paired browsers that have not chosen a theme or language follow this PC's window: its preferences are the core's
  // `hostState.displayPreferences`, sent whenever the link comes up and, by the operation lane, whenever a desktop
  // setting change is announced.
  localProtocol.onEvent((event) => {
    if (event.type !== 'status' || (event as { status: { state: string } }).status.state !== 'ready') return;
    void readHostWindowDisplayPreferences(getMainWindow(), app.getLocale())
      .then((value) => localProtocol.call('host/state/set', { key: 'displayPreferences', value }))
      .catch((error: unknown) =>
        getDiagnostics()?.write('display-preferences-publish-failed', {
          message: error instanceof Error ? error.message : String(error),
        })
      );
  });
  // A deleted session lets go of its in-app browser pages. The window deletes over its own core link now, so main learns of
  // it from the core's `thread/deleted` (what the old deleteSession IPC handler did after the delete).
  localProtocol.onEvent((event) => {
    if (event.type !== 'notification') return;
    const { method, params } = (event as { notification: { method: string; params?: unknown } }).notification;
    if (method !== 'thread/deleted') return;
    const threadId = (params as { threadId?: unknown } | undefined)?.threadId;
    if (typeof threadId !== 'string' || !threadId) return;
    // No row edge follows a deleted session: its tabs, watchers and versions go here, its held turn unpublished.
    void releaseDeletedSession([
      () => getBrowserHost()?.releaseSession(threadId),
      () => visualize.releaseSession(threadId),
      () => endSessionRuntime(threadId),
    ]);
  });
  // Visualize holds the panel for each Lead turn while it is working (releasing on user wait or turn end): a row's own
  // edge says when a turn starts, waits, resumes and ends (the roster below coalesces turns that follow one another).
  localProtocol.onEvent((event) => {
    if (event.type !== 'notification') return;
    const { method, params } = (event as { notification: { method: string; params?: unknown } }).notification;
    if (method !== 'thread/started' && method !== 'thread/summary/updated') return;
    void visualize.observeTurnEdge(
      (
        params as
          | {
              thread?: {
                id?: unknown;
                leadWorking?: unknown;
                awaitingApproval?: unknown;
                awaitingQuestion?: unknown;
              };
            }
          | undefined
      )?.thread ?? {}
    );
  });
  // The core owns a takeover card as a server request: it starts the takeover here, and its resolution - an answer, or the
  // card's own 15-minute expiry - ends it and the page it handed over.
  localProtocol.onEvent(createTakeoverFeed((update) => onTakeoverState(update)));
  localProtocol.onEvent(
    createOpenRequestedHandler({
      // Not delivered here: this process's browser host handed the request to its window directly before it reported it
      // (`host/browser/surface`); the core's `ui/openRequested` is for the other attached clients, paired phones.
      browser: () => {},
      // The window's own core link receives `ui/openRequested{kind: terminal}` itself (renderer core-direct/api-terminal.ts);
      terminal: () => {},
      visualize: (event) => visualize.openRequested(event),
      watchNewTab: (sessionId, requestId) => getBrowserHost()?.watchNewTab(sessionId, requestId),
      notify: (method, params) => localProtocol.notify(method, params),
    })
  );
  // A saved PC's presence is part of the core's pushed `remote` section: windows re-read their PC lists on it.
  localProtocol.watchSection('remote', () => notifyHostListsChanged());
}
