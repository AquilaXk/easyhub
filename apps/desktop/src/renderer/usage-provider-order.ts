// Shared provider display order (Usage panel ↔ Settings → Providers) and
// per-provider hidden usage limits preferences. Stored locally & synced across windows.
import { safeLocalStorage } from './local-storage';

export const SHARED_PROVIDER_ORDER_KEY = 'easyhub.desktop.provider-order.v1';
export const HIDDEN_USAGE_PROVIDERS_KEY = 'easyhub.desktop.usage-hidden-providers.v1';
const CHANGE_EVENT = 'easyhub:usage-provider-prefs-changed';

function readStringList(key: string): string[] {
  try {
    const raw = safeLocalStorage()?.getItem(key);
    if (!raw) return [];
    const parsed = JSON.parse(raw) as unknown;
    return Array.isArray(parsed)
      ? parsed.filter((entry): entry is string => typeof entry === 'string' && entry.length > 0)
      : [];
  } catch {
    return [];
  }
}

function writeStringList(key: string, values: readonly string[]): void {
  const unique = [...new Set(values.filter(Boolean))];
  safeLocalStorage()?.setItem(key, JSON.stringify(unique));
  if (typeof window !== 'undefined') {
    window.dispatchEvent(new window.Event(CHANGE_EVENT));
  }
}

export function getSharedProviderOrder(): string[] {
  return readStringList(SHARED_PROVIDER_ORDER_KEY);
}

export function setSharedProviderOrder(order: readonly string[]): void {
  writeStringList(SHARED_PROVIDER_ORDER_KEY, order);
}

/** Moves `sourceId` before or after `targetId` in the shared provider order. */
export function reorderSharedProviderOrder(
  currentIds: readonly string[],
  sourceId: string,
  targetId: string,
  placement: 'before' | 'after' = 'before'
): string[] {
  if (!sourceId || !targetId || sourceId === targetId) return [...currentIds];
  const merged = applySharedProviderOrder(currentIds, getSharedProviderOrder());
  const withoutSource = merged.filter((id) => id !== sourceId);
  const targetIndex = withoutSource.indexOf(targetId);
  if (targetIndex < 0) return merged;
  const insertAt = placement === 'after' ? targetIndex + 1 : targetIndex;
  withoutSource.splice(insertAt, 0, sourceId);
  setSharedProviderOrder(withoutSource);
  return withoutSource;
}

/** Orders `ids` according to `preferredOrder`, appending any new ids in their original order. */
export function applySharedProviderOrder(ids: readonly string[], preferredOrder: readonly string[]): string[] {
  if (preferredOrder.length === 0) return [...ids];
  const rank = new Map(preferredOrder.map((id, index) => [id, index]));
  return [...ids].sort((left, right) => {
    const leftRank = rank.get(left);
    const rightRank = rank.get(right);
    if (leftRank !== undefined && rightRank !== undefined) return leftRank - rightRank;
    if (leftRank !== undefined) return -1;
    if (rightRank !== undefined) return 1;
    return 0;
  });
}

export function getHiddenUsageProviders(): string[] {
  return readStringList(HIDDEN_USAGE_PROVIDERS_KEY);
}

export function setUsageProviderHidden(providerKey: string, hidden: boolean): string[] {
  const current = new Set(getHiddenUsageProviders());
  if (hidden) current.add(providerKey);
  else current.delete(providerKey);
  const next = [...current];
  writeStringList(HIDDEN_USAGE_PROVIDERS_KEY, next);
  return next;
}

export function clearHiddenUsageProviders(): void {
  writeStringList(HIDDEN_USAGE_PROVIDERS_KEY, []);
}

export function subscribeUsageProviderPrefs(listener: () => void): () => void {
  if (typeof window === 'undefined') return () => undefined;
  const onStorage = (event: StorageEvent) => {
    if (event.key === SHARED_PROVIDER_ORDER_KEY || event.key === HIDDEN_USAGE_PROVIDERS_KEY) listener();
  };
  window.addEventListener(CHANGE_EVENT, listener);
  window.addEventListener('storage', onStorage);
  return () => {
    window.removeEventListener(CHANGE_EVENT, listener);
    window.removeEventListener('storage', onStorage);
  };
}
