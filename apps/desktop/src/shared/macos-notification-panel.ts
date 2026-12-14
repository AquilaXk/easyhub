import type { NotificationChimeTone } from './notification-chime';

// WHY: Fixed 384x320 transparent panel avoids resizing transparent windows on macOS (which flickers)
// while fitting up to three notification cards cleanly in the screen corner.
export const MACOS_NOTIFICATION_PANEL_WIDTH = 384;
export const MACOS_NOTIFICATION_PANEL_HEIGHT = 320;
// WHY: Keeps cards clear of the macOS menu bar and right screen edge.
export const MACOS_NOTIFICATION_PANEL_MARGIN = 16;
// WHY: Caps stacked cards inside the fixed 320px height so notifications never clip off-panel.
export const MACOS_NOTIFICATION_MAX_CARDS = 3;
// WHY: Auto-dismisses transient notifications after 6 seconds while pausing on pointer hover.
export const MACOS_NOTIFICATION_AUTO_DISMISS_MS = 6_000;

export type MacNotificationPanelTheme = 'dark' | 'light';

export interface MacNotificationCardPayload {
  readonly id: string;
  readonly title: string;
  readonly body: string;
  readonly tone: NotificationChimeTone;
  readonly dismissLabel: string;
}

export interface MacNotificationPanelState {
  readonly theme: MacNotificationPanelTheme;
  readonly cards: readonly MacNotificationCardPayload[];
}

export interface MacNotificationChimePayload {
  readonly ok: boolean;
  readonly volume: number;
}

export const MACOS_NOTIFICATION_PANEL_IPC = {
  state: 'easyhub:macos-notification-panel:state',
  chime: 'easyhub:macos-notification-panel:chime',
  ready: 'easyhub:macos-notification-panel:ready',
  hover: 'easyhub:macos-notification-panel:hover',
  click: 'easyhub:macos-notification-panel:click',
  dismiss: 'easyhub:macos-notification-panel:dismiss',
} as const;
