import { useEffect, useState } from 'react';
import { safeLocalStorage } from './local-storage';

const STORAGE_KEY = 'easyhub.desktop.conversation-outline.v1';
const CHANGE_EVENT = 'easyhub:conversation-outline';

export function isConversationOutlineEnabled(): boolean {
  try {
    const raw = safeLocalStorage()?.getItem(STORAGE_KEY);
    return raw !== 'false';
  } catch {
    return true;
  }
}

export function setConversationOutlineEnabled(enabled: boolean): void {
  const next = Boolean(enabled);
  try {
    safeLocalStorage()?.setItem(STORAGE_KEY, next ? 'true' : 'false');
  } catch {
    // Storage-less hosts keep the in-memory change via event broadcast.
  }
  if (typeof window !== 'undefined' && typeof window.dispatchEvent === 'function') {
    window.dispatchEvent(new window.CustomEvent(CHANGE_EVENT, { detail: next }));
  }
}

export function toggleConversationOutlineEnabled(): boolean {
  const next = !isConversationOutlineEnabled();
  setConversationOutlineEnabled(next);
  return next;
}

export function useConversationOutlineEnabled(): boolean {
  const [enabled, setEnabled] = useState<boolean>(isConversationOutlineEnabled);
  useEffect(() => {
    const sync = () => setEnabled(isConversationOutlineEnabled());
    const onCustom = (event: Event) => {
      const detail = (event as CustomEvent<unknown>).detail;
      if (typeof detail === 'boolean') setEnabled(detail);
      else sync();
    };
    const onStorage = (event: StorageEvent) => {
      if (event.key === STORAGE_KEY || event.key === null) sync();
    };
    window.addEventListener(CHANGE_EVENT, onCustom);
    window.addEventListener('storage', onStorage);
    return () => {
      window.removeEventListener(CHANGE_EVENT, onCustom);
      window.removeEventListener('storage', onStorage);
    };
  }, []);
  return enabled;
}
