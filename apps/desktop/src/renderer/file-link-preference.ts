// Preference controlling whether file links open in the in-app viewer or the
// OS default application. Dangerous/executable/macro/network files always
// require explicit user confirmation regardless of preference.
import { requiresFileLaunchConfirmation } from '../shared/local-files';
import { safeLocalStorage } from './local-storage';

export type FileLinkOpenMode = 'in-app' | 'os-default';

export const FILE_LINK_OPEN_KEY = 'easyhub.desktop.file-link-open.v1';
const FILE_LINK_OPEN_EVENT = 'easyhub:file-link-open-changed';

const NETWORK_PATH_RE = /^(?:\\\\|\/\/|smb:|afp:|nfs:|file:\/\/\/\/)/i;
const MACRO_OR_SCRIPT_EXT_RE =
  /\.(?:xlsm|docm|pptm|dotm|xltm|potm|exe|msi|bat|cmd|ps1|vbs|vbe|js|jse|wsf|wsh|scr|com|pif|cpl|hta|jar|sh|command|app|dmg|pkg|lnk|url)$/i;

export function getFileLinkOpenMode(): FileLinkOpenMode {
  return safeLocalStorage()?.getItem(FILE_LINK_OPEN_KEY) === 'os-default' ? 'os-default' : 'in-app';
}

export function setFileLinkOpenMode(mode: FileLinkOpenMode): void {
  safeLocalStorage()?.setItem(FILE_LINK_OPEN_KEY, mode);
  if (typeof window !== 'undefined') {
    window.dispatchEvent(new window.Event(FILE_LINK_OPEN_EVENT));
  }
}

export function subscribeFileLinkOpenMode(listener: () => void): () => void {
  if (typeof window === 'undefined') return () => undefined;
  const onStorage = (event: StorageEvent) => {
    if (event.key === FILE_LINK_OPEN_KEY) listener();
  };
  window.addEventListener(FILE_LINK_OPEN_EVENT, listener);
  window.addEventListener('storage', onStorage);
  return () => {
    window.removeEventListener(FILE_LINK_OPEN_EVENT, listener);
    window.removeEventListener('storage', onStorage);
  };
}

/** Returns true when opening `filePath` via OS default app must prompt first
 *  (executable, macro-enabled document, script, or UNC/network path). */
export function requiresExternalFileLinkPrompt(filePath: string): boolean {
  const trimmed = filePath.trim();
  if (!trimmed) return true;
  if (NETWORK_PATH_RE.test(trimmed)) return true;
  if (MACRO_OR_SCRIPT_EXT_RE.test(trimmed)) return true;
  return requiresFileLaunchConfirmation(trimmed);
}
