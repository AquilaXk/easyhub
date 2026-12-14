import { ipcRenderer } from 'electron';
import {
  MACOS_NOTIFICATION_PANEL_IPC,
  type MacNotificationCardPayload,
  type MacNotificationChimePayload,
  type MacNotificationPanelState,
} from '../shared/macos-notification-panel';
import { playWebAudioChime } from '../shared/notification-chime';

// Sandboxed preload for the unsigned macOS floating notification panel:
// owns DOM rendering (textContent only, no innerHTML), pointer hover forwarding,
// click/dismiss IPC, and Web Audio sine-wave chime playback.

let hovering = false;
let lastPointer: { x: number; y: number } | null = null;

function reportHover(next: boolean): void {
  if (hovering === next) return;
  hovering = next;
  ipcRenderer.send(MACOS_NOTIFICATION_PANEL_IPC.hover, next);
}

function updateHoverFromPoint(clientX: number, clientY: number): void {
  const target = document.elementFromPoint(clientX, clientY);
  reportHover(Boolean(target?.closest('.notice-card')));
}

function renderCard(card: MacNotificationCardPayload): HTMLElement {
  const article = document.createElement('article');
  article.className = `notice-card tone-${card.tone}`;
  article.setAttribute('data-card-id', card.id);
  article.setAttribute('role', 'status');
  article.setAttribute('aria-live', card.tone === 'error' ? 'assertive' : 'polite');

  const accent = document.createElement('span');
  accent.className = 'notice-accent';
  accent.setAttribute('aria-hidden', 'true');

  const action = document.createElement('button');
  action.type = 'button';
  action.className = 'notice-main';
  action.setAttribute('aria-label', card.body ? `${card.title}: ${card.body}` : card.title);
  action.addEventListener('click', (event) => {
    if (!event.isTrusted) return;
    reportHover(false);
    ipcRenderer.send(MACOS_NOTIFICATION_PANEL_IPC.click, card.id);
  });

  const title = document.createElement('div');
  title.className = 'notice-title';
  title.textContent = card.title;

  const body = document.createElement('div');
  body.className = 'notice-body';
  body.textContent = card.body;

  action.append(title);
  if (card.body) action.append(body);

  const close = document.createElement('button');
  close.type = 'button';
  close.className = 'notice-close';
  close.setAttribute('aria-label', card.dismissLabel);
  close.textContent = '×';
  close.addEventListener('click', (event) => {
    if (!event.isTrusted) return;
    event.stopPropagation();
    ipcRenderer.send(MACOS_NOTIFICATION_PANEL_IPC.dismiss, card.id);
  });

  article.append(accent, action, close);
  return article;
}

function applyState(state: MacNotificationPanelState): void {
  document.documentElement.dataset.theme = state.theme === 'light' ? 'light' : 'dark';
  const stack = document.getElementById('notice-stack');
  if (!stack) return;
  stack.replaceChildren(...state.cards.map(renderCard));
  if (state.cards.length === 0) {
    lastPointer = null;
    reportHover(false);
    return;
  }
  if (lastPointer) {
    // Re-evaluate hit-testing after card mutations so dismissing/evicting a card under a
    // stationary cursor immediately restores click-through and auto-dismiss timers.
    updateHoverFromPoint(lastPointer.x, lastPointer.y);
  } else {
    reportHover(false);
  }
}

window.addEventListener('DOMContentLoaded', () => {
  window.addEventListener(
    'mousemove',
    (event) => {
      lastPointer = { x: event.clientX, y: event.clientY };
      updateHoverFromPoint(event.clientX, event.clientY);
    },
    { passive: true }
  );
  document.addEventListener('mouseleave', () => {
    lastPointer = null;
    reportHover(false);
  });
  window.addEventListener('blur', () => {
    lastPointer = null;
    reportHover(false);
  });

  ipcRenderer.on(MACOS_NOTIFICATION_PANEL_IPC.state, (_event, state: MacNotificationPanelState) => {
    if (!state || !Array.isArray(state.cards)) return;
    applyState(state);
  });

  ipcRenderer.on(MACOS_NOTIFICATION_PANEL_IPC.chime, (_event, payload: MacNotificationChimePayload) => {
    const ok = payload?.ok !== false;
    const volume = typeof payload?.volume === 'number' ? payload.volume : 100;
    void playWebAudioChime({ ok, volume }).catch(() => undefined);
  });

  ipcRenderer.send(MACOS_NOTIFICATION_PANEL_IPC.ready);
});
