// Single-tab mode preference. Defaults to false so multi-tab workflows and
// existing Playwright E2E multi-tab assertions stay unchanged unless opted in.
import { safeLocalStorage } from './local-storage';

export const SINGLE_TAB_STORAGE_KEY = 'easyhub.desktop.single-tab.v1';
const SINGLE_TAB_CHANGE_EVENT = 'easyhub:single-tab-changed';

export function getSingleTabMode(): boolean {
  return safeLocalStorage()?.getItem(SINGLE_TAB_STORAGE_KEY) === 'true';
}

export function setSingleTabMode(enabled: boolean): void {
  safeLocalStorage()?.setItem(SINGLE_TAB_STORAGE_KEY, enabled ? 'true' : 'false');
  if (typeof window !== 'undefined') {
    window.dispatchEvent(new window.Event(SINGLE_TAB_CHANGE_EVENT));
  }
}

export function subscribeSingleTabMode(listener: () => void): () => void {
  if (typeof window === 'undefined') return () => undefined;
  const onStorage = (event: StorageEvent) => {
    if (event.key === SINGLE_TAB_STORAGE_KEY) listener();
  };
  window.addEventListener(SINGLE_TAB_CHANGE_EVENT, listener);
  window.addEventListener('storage', onStorage);
  return () => {
    window.removeEventListener(SINGLE_TAB_CHANGE_EVENT, listener);
    window.removeEventListener('storage', onStorage);
  };
}
