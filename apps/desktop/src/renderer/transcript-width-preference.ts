import { useSyncExternalStore } from 'react';
import { safeLocalStorage } from './local-storage';
import { syncTranscriptWidths } from './transcript-list-resize-patch';

/** Reading column width for desktop conversation transcripts:
 *  - `default`: standard centered reading column (800–848px at >=768px panes).
 *  - `wide`: expanded centered column for dense diffs, tables, and math.
 *  - `full`: edge-to-edge transcript spanning the full pane width. */
export type TranscriptWidth = 'default' | 'wide' | 'full';

export const DEFAULT_TRANSCRIPT_WIDTH: TranscriptWidth = 'default';
const STORAGE_KEY = 'easyhub.desktop.transcript-width.v1';
const CHANGE_EVENT = 'easyhub:transcript-width';

export function normalizeTranscriptWidth(raw: unknown): TranscriptWidth {
  if (raw === 'wide' || raw === 'full') return raw;
  return DEFAULT_TRANSCRIPT_WIDTH;
}

export function getTranscriptWidth(): TranscriptWidth {
  try {
    return normalizeTranscriptWidth(safeLocalStorage()?.getItem(STORAGE_KEY));
  } catch {
    return DEFAULT_TRANSCRIPT_WIDTH;
  }
}

export function setTranscriptWidth(width: TranscriptWidth): boolean {
  const next = normalizeTranscriptWidth(width);
  let saved = true;
  try {
    const storage = safeLocalStorage();
    if (storage) storage.setItem(STORAGE_KEY, next);
  } catch {
    saved = false;
  }
  if (typeof window !== 'undefined' && typeof window.dispatchEvent === 'function') {
    window.dispatchEvent(new window.CustomEvent(CHANGE_EVENT, { detail: next }));
    if (typeof window.requestAnimationFrame === 'function') {
      window.requestAnimationFrame(() => syncTranscriptWidths());
    } else {
      syncTranscriptWidths();
    }
  }
  return saved;
}

export function subscribeTranscriptWidth(listener: () => void): () => void {
  if (typeof window === 'undefined') return () => {};
  const onChange = () => listener();
  const onStorage = (event: StorageEvent) => {
    if (event.key === STORAGE_KEY || event.key === null) listener();
  };
  window.addEventListener(CHANGE_EVENT, onChange);
  window.addEventListener('storage', onStorage);
  return () => {
    window.removeEventListener(CHANGE_EVENT, onChange);
    window.removeEventListener('storage', onStorage);
  };
}

export function useTranscriptWidth(): TranscriptWidth {
  return useSyncExternalStore(subscribeTranscriptWidth, getTranscriptWidth, () => DEFAULT_TRANSCRIPT_WIDTH);
}
