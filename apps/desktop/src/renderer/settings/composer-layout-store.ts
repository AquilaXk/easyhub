// Settings → Composer: separate customizable layouts for PC/phone and New task/chat.
// Each surface holds an ordered list of enabled chips, synced across windows via localStorage.
import { safeLocalStorage } from '../local-storage';

export type ComposerLayoutSurface = 'pc-new' | 'pc-chat' | 'phone-new' | 'phone-chat';

export const COMPOSER_LAYOUT_CHIPS = [
  'usage',
  'context',
  'time',
  'project',
  'other-conversations',
  'pr',
  'outputs',
  'schedules',
  'studio',
] as const;

export type ComposerLayoutChipId = (typeof COMPOSER_LAYOUT_CHIPS)[number];

export type ComposerLayoutPreferences = Record<ComposerLayoutSurface, ComposerLayoutChipId[]>;

export const COMPOSER_LAYOUT_STORAGE_KEY = 'easyhub.desktop.composer-layout.v1';
const COMPOSER_LAYOUT_EVENT = 'easyhub:composer-layout-changed';
const CHIP_SET = new Set<string>(COMPOSER_LAYOUT_CHIPS);

export const DEFAULT_COMPOSER_LAYOUT: ComposerLayoutPreferences = {
  'pc-new': ['project', 'other-conversations', 'schedules', 'studio'],
  'pc-chat': ['usage', 'context', 'time', 'project', 'pr', 'outputs'],
  'phone-new': ['project', 'schedules', 'studio'],
  'phone-chat': ['usage', 'context', 'project', 'outputs'],
};

function sanitizeChips(value: unknown, fallback: readonly ComposerLayoutChipId[]): ComposerLayoutChipId[] {
  if (!Array.isArray(value)) return [...fallback];
  const seen = new Set<ComposerLayoutChipId>();
  const out: ComposerLayoutChipId[] = [];
  for (const item of value) {
    if (typeof item === 'string' && CHIP_SET.has(item)) {
      const chip = item as ComposerLayoutChipId;
      if (!seen.has(chip)) {
        seen.add(chip);
        out.push(chip);
      }
    }
  }
  return out;
}

export function normalizeComposerLayout(raw: unknown): ComposerLayoutPreferences {
  const input = raw && typeof raw === 'object' ? (raw as Record<string, unknown>) : {};
  return {
    'pc-new': sanitizeChips(input['pc-new'], DEFAULT_COMPOSER_LAYOUT['pc-new']),
    'pc-chat': sanitizeChips(input['pc-chat'], DEFAULT_COMPOSER_LAYOUT['pc-chat']),
    'phone-new': sanitizeChips(input['phone-new'], DEFAULT_COMPOSER_LAYOUT['phone-new']),
    'phone-chat': sanitizeChips(input['phone-chat'], DEFAULT_COMPOSER_LAYOUT['phone-chat']),
  };
}

let cachedRaw: string | null = null;
let cachedLayout: ComposerLayoutPreferences = DEFAULT_COMPOSER_LAYOUT;

export function getComposerLayoutPreferences(): ComposerLayoutPreferences {
  const raw = safeLocalStorage()?.getItem(COMPOSER_LAYOUT_STORAGE_KEY) ?? null;
  if (raw === cachedRaw) return cachedLayout;
  cachedRaw = raw;
  if (!raw) {
    cachedLayout = DEFAULT_COMPOSER_LAYOUT;
    return cachedLayout;
  }
  try {
    cachedLayout = normalizeComposerLayout(JSON.parse(raw));
  } catch {
    cachedLayout = DEFAULT_COMPOSER_LAYOUT;
  }
  return cachedLayout;
}

export function saveComposerLayoutPreferences(next: ComposerLayoutPreferences): ComposerLayoutPreferences {
  const normalized = normalizeComposerLayout(next);
  const serialized = JSON.stringify(normalized);
  cachedRaw = serialized;
  cachedLayout = normalized;
  safeLocalStorage()?.setItem(COMPOSER_LAYOUT_STORAGE_KEY, serialized);
  if (typeof window !== 'undefined') {
    window.dispatchEvent(new window.Event(COMPOSER_LAYOUT_EVENT));
  }
  return normalized;
}

export function toggleComposerLayoutChip(
  surface: ComposerLayoutSurface,
  chip: ComposerLayoutChipId
): ComposerLayoutPreferences {
  const current = getComposerLayoutPreferences();
  const list = current[surface];
  const nextList = list.includes(chip) ? list.filter((entry) => entry !== chip) : [...list, chip];
  return saveComposerLayoutPreferences({ ...current, [surface]: nextList });
}

export function moveComposerLayoutChip(
  surface: ComposerLayoutSurface,
  chip: ComposerLayoutChipId,
  direction: -1 | 1
): ComposerLayoutPreferences {
  const current = getComposerLayoutPreferences();
  const list = [...current[surface]];
  const index = list.indexOf(chip);
  const target = index + direction;
  if (index < 0 || target < 0 || target >= list.length) return current;
  const [moved] = list.splice(index, 1);
  list.splice(target, 0, moved);
  return saveComposerLayoutPreferences({ ...current, [surface]: list });
}

export function resetComposerLayoutSurface(surface: ComposerLayoutSurface): ComposerLayoutPreferences {
  const current = getComposerLayoutPreferences();
  return saveComposerLayoutPreferences({
    ...current,
    [surface]: [...DEFAULT_COMPOSER_LAYOUT[surface]],
  });
}

export function subscribeComposerLayout(listener: () => void): () => void {
  if (typeof window === 'undefined') return () => undefined;
  const onStorage = (event: StorageEvent) => {
    if (event.key === COMPOSER_LAYOUT_STORAGE_KEY) listener();
  };
  window.addEventListener(COMPOSER_LAYOUT_EVENT, listener);
  window.addEventListener('storage', onStorage);
  return () => {
    window.removeEventListener(COMPOSER_LAYOUT_EVENT, listener);
    window.removeEventListener('storage', onStorage);
  };
}
