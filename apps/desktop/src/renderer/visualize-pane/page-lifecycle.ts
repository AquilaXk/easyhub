/** Bounded lifecycle for Visualize pane pages:
 *  - Keeps at most `VISUALIZE_MAX_LIVE_PAGES` (4) live pages using LRU order.
 *  - Unloads hidden pages after `VISUALIZE_HIDDEN_UNLOAD_MS` (10s) of inactivity.
 *  - Saves and transparently restores scroll position and non-secret form state
 *    across unload / re-activation. */
import { postToPage } from '../../shared/visualize-feedback';

export const VISUALIZE_MAX_LIVE_PAGES = 4;
export const VISUALIZE_HIDDEN_UNLOAD_MS = 10_000;
const MAX_SAVED_STATES = 24;
const MAX_SAVED_FIELDS = 200;

export interface SavedFormField {
  key: string;
  tag: 'input' | 'textarea' | 'select';
  type?: string;
  value: string;
  checked?: boolean;
  selectedIndices?: number[];
}

export interface SavedVisualizePageState {
  scrollX: number;
  scrollY: number;
  fields: SavedFormField[];
  savedAt: number;
}

function fieldKey(el: Element, index: number): string {
  const id = el.getAttribute('id');
  if (id) return `id:${id}`;
  const name = el.getAttribute('name');
  if (name) return `name:${el.tagName.toLowerCase()}:${name}:${index}`;
  return `idx:${el.tagName.toLowerCase()}:${index}`;
}

/** Captures scroll position and non-secret form state from an iframe document
 *  when same-origin accessible; falls back to the last reported scroll coordinates. */
export function captureIframePageState(
  iframe: HTMLIFrameElement | null,
  fallbackScroll?: { x: number; y: number } | null
): SavedVisualizePageState | null {
  let scrollX = fallbackScroll?.x ?? 0;
  let scrollY = fallbackScroll?.y ?? 0;
  const fields: SavedFormField[] = [];
  let hasData = Boolean(fallbackScroll && (fallbackScroll.x !== 0 || fallbackScroll.y !== 0));
  if (iframe) {
    try {
      const win = iframe.contentWindow;
      const doc = iframe.contentDocument;
      if (win && doc) {
        const sx = Number(win.scrollX ?? doc.documentElement?.scrollLeft ?? 0);
        const sy = Number(win.scrollY ?? doc.documentElement?.scrollTop ?? 0);
        if (Number.isFinite(sx) && Number.isFinite(sy)) {
          scrollX = sx;
          scrollY = sy;
          if (sx !== 0 || sy !== 0) hasData = true;
        }
        const controls = doc.querySelectorAll('input, textarea, select');
        for (let i = 0; i < controls.length && fields.length < MAX_SAVED_FIELDS; i += 1) {
          const el = controls[i];
          const tag = el.tagName.toLowerCase();
          if (tag === 'input') {
            const input = el as HTMLInputElement;
            const type = (input.type || 'text').toLowerCase();
            // Never persist password, hidden, file, or button inputs.
            if (['password', 'hidden', 'file', 'submit', 'button', 'reset', 'image'].includes(type)) continue;
            if (type === 'checkbox' || type === 'radio') {
              if (input.checked !== input.defaultChecked) {
                fields.push({ key: fieldKey(el, i), tag: 'input', type, value: input.value, checked: input.checked });
                hasData = true;
              }
            } else if (input.value !== input.defaultValue) {
              fields.push({ key: fieldKey(el, i), tag: 'input', type, value: input.value });
              hasData = true;
            }
          } else if (tag === 'textarea') {
            const textarea = el as HTMLTextAreaElement;
            if (textarea.value !== textarea.defaultValue) {
              fields.push({ key: fieldKey(el, i), tag: 'textarea', value: textarea.value });
              hasData = true;
            }
          } else if (tag === 'select') {
            const select = el as HTMLSelectElement;
            const selectedIndices: number[] = [];
            let changed = false;
            for (let optIdx = 0; optIdx < select.options.length; optIdx += 1) {
              const opt = select.options[optIdx];
              if (opt.selected) selectedIndices.push(optIdx);
              if (opt.selected !== opt.defaultSelected) changed = true;
            }
            if (changed) {
              fields.push({ key: fieldKey(el, i), tag: 'select', value: select.value, selectedIndices });
              hasData = true;
            }
          }
        }
      }
    } catch {
      // Cross-origin or detached iframe: keep fallback scroll position only.
    }
  }
  return hasData ? { scrollX, scrollY, fields, savedAt: Date.now() } : null;
}

/** Restores scroll position and non-secret form state into a reloaded iframe. */
export function restoreIframePageState(iframe: HTMLIFrameElement | null, saved: SavedVisualizePageState): boolean {
  if (!iframe) return false;
  let restored = false;
  if (saved.scrollX !== 0 || saved.scrollY !== 0) {
    postToPage(iframe, { type: 'scroll-to', x: saved.scrollX, y: saved.scrollY });
    restored = true;
  }
  try {
    const win = iframe.contentWindow;
    const doc = iframe.contentDocument;
    if (win && doc) {
      if (saved.scrollX !== 0 || saved.scrollY !== 0) {
        win.scrollTo?.(saved.scrollX, saved.scrollY);
      }
      if (saved.fields.length) {
        const controls = doc.querySelectorAll('input, textarea, select');
        const byKey = new Map<string, Element>();
        for (let i = 0; i < controls.length; i += 1) {
          byKey.set(fieldKey(controls[i], i), controls[i]);
        }
        for (const entry of saved.fields) {
          const el = byKey.get(entry.key);
          if (!el) continue;
          if (entry.tag === 'input') {
            const input = el as HTMLInputElement;
            const type = (input.type || 'text').toLowerCase();
            if (type === 'password') continue;
            if (type === 'checkbox' || type === 'radio') {
              if (typeof entry.checked === 'boolean') input.checked = entry.checked;
            } else {
              input.value = entry.value;
            }
            restored = true;
          } else if (entry.tag === 'textarea') {
            (el as HTMLTextAreaElement).value = entry.value;
            restored = true;
          } else if (entry.tag === 'select') {
            const select = el as HTMLSelectElement;
            if (entry.selectedIndices) {
              const selected = new Set(entry.selectedIndices);
              for (let optIdx = 0; optIdx < select.options.length; optIdx += 1) {
                select.options[optIdx].selected = selected.has(optIdx);
              }
            } else {
              select.value = entry.value;
            }
            restored = true;
          }
        }
      }
    }
  } catch {
    // Cross-origin frame relies on postToPage scroll restore.
  }
  return restored;
}

export interface VisualizePageLifecycleOptions {
  maxLive?: number;
  hiddenUnloadMs?: number;
  onChange?: () => void;
  captureState?: (tabId: string) => SavedVisualizePageState | null;
  setTimeoutFn?: (callback: () => void, ms: number) => ReturnType<typeof setTimeout>;
  clearTimeoutFn?: (id: ReturnType<typeof setTimeout>) => void;
}

/** Deterministic LRU + hidden-inactivity unload manager for Visualize tabs. */
export class VisualizePageLifecycleManager {
  private readonly maxLive: number;
  private readonly hiddenUnloadMs: number;
  private readonly onChange: () => void;
  private readonly captureState?: (tabId: string) => SavedVisualizePageState | null;
  private readonly schedule: (callback: () => void, ms: number) => ReturnType<typeof setTimeout>;
  private readonly cancel: (id: ReturnType<typeof setTimeout>) => void;
  /** Most-recently-used order (index 0 = most recent). */
  private live: string[] = [];
  private activeTabId = '';
  private panelVisible = true;
  private readonly unloadTimers = new Map<string, ReturnType<typeof setTimeout>>();
  private readonly savedStates = new Map<string, SavedVisualizePageState>();

  constructor(options: VisualizePageLifecycleOptions = {}) {
    this.maxLive = Math.max(1, options.maxLive ?? VISUALIZE_MAX_LIVE_PAGES);
    this.hiddenUnloadMs = Math.max(0, options.hiddenUnloadMs ?? VISUALIZE_HIDDEN_UNLOAD_MS);
    this.onChange = options.onChange ?? (() => {});
    this.captureState = options.captureState;
    this.schedule = options.setTimeoutFn ?? ((fn, ms) => setTimeout(fn, ms));
    this.cancel = options.clearTimeoutFn ?? ((id) => clearTimeout(id));
  }

  liveTabIds(): string[] {
    return [...this.live];
  }

  savedState(tabId: string): SavedVisualizePageState | undefined {
    return this.savedStates.get(tabId);
  }

  saveState(tabId: string, state: SavedVisualizePageState | null): void {
    if (!tabId || !state) return;
    this.savedStates.delete(tabId);
    this.savedStates.set(tabId, state);
    while (this.savedStates.size > MAX_SAVED_STATES) {
      const oldest = this.savedStates.keys().next().value;
      if (oldest === undefined) break;
      this.savedStates.delete(oldest);
    }
  }

  consumeSavedState(tabId: string): SavedVisualizePageState | undefined {
    const state = this.savedStates.get(tabId);
    if (state) this.savedStates.delete(tabId);
    return state;
  }

  setPanelVisible(visible: boolean): void {
    if (this.panelVisible === visible) return;
    this.panelVisible = visible;
    if (!visible) {
      for (const tabId of this.live) this.armHiddenUnload(tabId);
    } else if (this.activeTabId) {
      this.cancelUnload(this.activeTabId);
      if (!this.live.includes(this.activeTabId)) this.activate(this.activeTabId);
    }
  }

  activate(tabId: string): void {
    const previous = this.activeTabId;
    this.activeTabId = tabId;
    if (previous && previous !== tabId && this.live.includes(previous)) {
      this.snapshot(previous);
      this.armHiddenUnload(previous);
    }
    if (!tabId) return;
    this.cancelUnload(tabId);
    const next = [tabId, ...this.live.filter((id) => id !== tabId)];
    let changed = next.length !== this.live.length || next.some((id, idx) => this.live[idx] !== id);
    while (next.length > this.maxLive) {
      const evicted = next.pop();
      if (evicted) {
        this.snapshot(evicted);
        this.cancelUnload(evicted);
        changed = true;
      }
    }
    this.live = next;
    if (!this.panelVisible) this.armHiddenUnload(tabId);
    if (changed) this.onChange();
  }

  syncTabs(existingIds: readonly string[]): void {
    const valid = new Set(existingIds);
    let changed = false;
    const kept = this.live.filter((id) => valid.has(id));
    if (kept.length !== this.live.length) {
      for (const id of this.live) {
        if (!valid.has(id)) {
          this.cancelUnload(id);
          this.savedStates.delete(id);
        }
      }
      this.live = kept;
      changed = true;
    }
    for (const id of [...this.savedStates.keys()]) {
      if (!valid.has(id)) this.savedStates.delete(id);
    }
    if (this.activeTabId && !valid.has(this.activeTabId)) this.activeTabId = '';
    if (changed) this.onChange();
  }

  close(tabId: string): void {
    this.cancelUnload(tabId);
    this.savedStates.delete(tabId);
    const next = this.live.filter((id) => id !== tabId);
    if (this.activeTabId === tabId) this.activeTabId = '';
    if (next.length !== this.live.length) {
      this.live = next;
      this.onChange();
    }
  }

  dispose(): void {
    for (const timer of this.unloadTimers.values()) this.cancel(timer);
    this.unloadTimers.clear();
    this.live = [];
    this.savedStates.clear();
    this.activeTabId = '';
  }

  private snapshot(tabId: string): void {
    const captured = this.captureState?.(tabId);
    if (captured) this.saveState(tabId, captured);
  }

  private cancelUnload(tabId: string): void {
    const timer = this.unloadTimers.get(tabId);
    if (timer !== undefined) {
      this.cancel(timer);
      this.unloadTimers.delete(tabId);
    }
  }

  private armHiddenUnload(tabId: string): void {
    this.cancelUnload(tabId);
    const timer = this.schedule(() => {
      this.unloadTimers.delete(tabId);
      if (this.panelVisible && this.activeTabId === tabId) return;
      if (!this.live.includes(tabId)) return;
      this.snapshot(tabId);
      this.live = this.live.filter((id) => id !== tabId);
      this.onChange();
    }, this.hiddenUnloadMs);
    this.unloadTimers.set(tabId, timer);
  }
}
