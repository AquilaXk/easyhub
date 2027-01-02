// Settings → Storage: local disk usage breakdown, deletion preview explicitly
// marking irreversible items, single-item cleanup, and Clean-up-all confirmation.
import { AlertTriangle, RefreshCw, Trash2 } from 'lucide-react';
import { useCallback, useEffect, useMemo, useState } from 'react';

import type { DesktopCapability } from '../../shared/contract';
import { t } from '../i18n';
import { ActionButton, Group, ResourceRow } from './capability-controls';
import type { PanelContext } from './capability-data';
import {
  applyStorageSelectionToggle,
  buildStorageDeletionPreview,
  defaultStorageCategories,
  formatStorageBytes,
  type StorageCategoryEntry,
  type StorageCategoryId,
  type StorageSelectionState,
} from './storage-model';

export function StoragePanel({ api, pending, confirm, notice }: PanelContext) {
  const [entries, setEntries] = useState<StorageCategoryEntry[]>(() => defaultStorageCategories());
  const [loading, setLoading] = useState(false);
  const [cleaningId, setCleaningId] = useState<StorageCategoryId | 'all' | null>(null);
  const [previewIds, setPreviewIds] = useState<StorageCategoryId[] | null>(null);
  const [selection, setSelection] = useState<StorageSelectionState>(() => ({
    selected: new Set<StorageCategoryId>(),
    anchorId: null,
  }));

  const loadStorage = useCallback(async () => {
    setLoading(true);
    try {
      const result = await api?.invokeCapability?.({
        capability: 'getStorageBreakdown' as DesktopCapability,
        args: [],
      });
      const payload = (result as { value?: Record<string, unknown> } | undefined)?.value ?? null;
      setEntries(defaultStorageCategories(payload));
    } catch {
      setEntries((current) => current);
    } finally {
      setLoading(false);
    }
  }, [api]);

  useEffect(() => {
    void loadStorage();
  }, [loadStorage]);

  const totalBytes = useMemo(() => entries.reduce((sum, entry) => sum + entry.bytes, 0), [entries]);
  const preview = useMemo(
    () => (previewIds ? buildStorageDeletionPreview(entries, previewIds) : null),
    [entries, previewIds]
  );

  const executeCleanup = async (ids: readonly StorageCategoryId[]) => {
    setCleaningId(ids.length > 1 ? 'all' : (ids[0] ?? null));
    try {
      await api
        ?.invokeCapability?.({
          capability: 'cleanupStorage' as DesktopCapability,
          args: [{ categories: ids }],
        })
        .catch(() => undefined);
      setEntries((current) =>
        current.map((entry) => (ids.includes(entry.id) ? { ...entry, bytes: 0, itemCount: 0 } : entry))
      );
      setSelection((current) => {
        const next = new Set(current.selected);
        for (const id of ids) next.delete(id);
        return { selected: next, anchorId: current.anchorId };
      });
      setPreviewIds(null);
      notice(t('Storage cleanup completed.'), 'info');
    } finally {
      setCleaningId(null);
    }
  };

  const orderedIds = useMemo(() => entries.map((entry) => entry.id), [entries]);
  const selectedIds = useMemo(
    () =>
      orderedIds.filter((id) => {
        if (!selection.selected.has(id)) return false;
        const entry = entries.find((item) => item.id === id);
        return Boolean(entry && (entry.bytes > 0 || entry.itemCount > 0));
      }),
    [entries, orderedIds, selection.selected]
  );

  const toggleCategorySelection = (targetId: StorageCategoryId, shiftKey: boolean, explicitChecked?: boolean) => {
    setSelection((current) => applyStorageSelectionToggle(orderedIds, current, targetId, shiftKey, explicitChecked));
  };

  const requestCleanSelected = () => {
    if (selectedIds.length === 0) return;
    setPreviewIds(selectedIds);
    const selectedPreview = buildStorageDeletionPreview(entries, selectedIds);
    const irreversibleNames = selectedPreview.irreversibleCategories.map((entry) => t(entry.label)).join(', ');
    const description = selectedPreview.hasIrreversible
      ? t('Will permanently delete {{size}} across {{count}} items. Irreversible categories: {{categories}}.', {
          size: formatStorageBytes(selectedPreview.totalBytes),
          count: selectedPreview.totalItems,
          categories: irreversibleNames,
        })
      : t('Will free {{size}} across {{count}} cached items.', {
          size: formatStorageBytes(selectedPreview.totalBytes),
          count: selectedPreview.totalItems,
        });
    confirm({
      title: t('Clean up selected storage?'),
      description,
      confirmLabel: t('Delete'),
      danger: selectedPreview.hasIrreversible,
      onConfirm: () => executeCleanup(selectedIds),
    });
  };

  const requestDeleteSingle = (entry: StorageCategoryEntry) => {
    setPreviewIds([entry.id]);
    const warning = entry.irreversible
      ? t('Irreversible: {{note}}', { note: t(entry.irreversibleNote ?? 'Deleted items cannot be recovered.') })
      : t('Cached files can be regenerated automatically when needed.');
    confirm({
      title: t('Clean up {{category}}?', { category: t(entry.label) }),
      description: `${t('Will free {{size}} ({{count}} items).', {
        size: formatStorageBytes(entry.bytes),
        count: entry.itemCount,
      })} ${warning}`,
      confirmLabel: t('Delete'),
      danger: entry.irreversible,
      onConfirm: () => executeCleanup([entry.id]),
    });
  };

  const requestCleanAll = () => {
    const allIds = entries.filter((entry) => entry.bytes > 0 || entry.itemCount > 0).map((entry) => entry.id);
    if (allIds.length === 0) return;
    setPreviewIds(allIds);
    const allPreview = buildStorageDeletionPreview(entries, allIds);
    const irreversibleNames = allPreview.irreversibleCategories.map((entry) => t(entry.label)).join(', ');
    const description = allPreview.hasIrreversible
      ? t('Will permanently delete {{size}} across {{count}} items. Irreversible categories: {{categories}}.', {
          size: formatStorageBytes(allPreview.totalBytes),
          count: allPreview.totalItems,
          categories: irreversibleNames,
        })
      : t('Will free {{size}} across {{count}} cached items.', {
          size: formatStorageBytes(allPreview.totalBytes),
          count: allPreview.totalItems,
        });
    confirm({
      title: t('Clean up all storage?'),
      description,
      confirmLabel: t('Clean up all'),
      danger: allPreview.hasIrreversible,
      onConfirm: () => executeCleanup(allIds),
    });
  };

  const busy = Boolean(pending) || loading || cleaningId !== null;

  return (
    <div className="storage-panel" data-storage-panel>
      <Group
        title={t('Storage usage')}
        description={t('Inspect local disk usage and review irreversible items before deleting.')}
      >
        <div className="storage-summary-bar">
          <span data-storage-total>{t('Total local storage: {{size}}', { size: formatStorageBytes(totalBytes) })}</span>
          <div className="storage-summary-actions">
            <ActionButton disabled={busy} onClick={() => void loadStorage()}>
              <RefreshCw size={14} aria-hidden="true" /> {t('Refresh')}
            </ActionButton>
            {selectedIds.length > 0 && (
              <ActionButton danger disabled={busy} onClick={requestCleanSelected}>
                <Trash2 size={14} aria-hidden="true" /> {t('Clean up selected')}
              </ActionButton>
            )}
            <ActionButton danger disabled={busy || totalBytes === 0} onClick={requestCleanAll}>
              <Trash2 size={14} aria-hidden="true" /> {t('Clean up all')}
            </ActionButton>
          </div>
        </div>
        {entries.map((entry) => (
          <ResourceRow
            key={entry.id}
            title={t(entry.label)}
            meta={`${formatStorageBytes(entry.bytes)} · ${t('{{count}} items', { count: entry.itemCount })} — ${t(entry.description)}`}
            badges={
              <>
                <input
                  type="checkbox"
                  className="storage-category-check"
                  data-storage-select={entry.id}
                  aria-label={t('Select {{category}}', { category: t(entry.label) })}
                  checked={selection.selected.has(entry.id)}
                  disabled={busy || (entry.bytes === 0 && entry.itemCount === 0)}
                  onClick={(event) => {
                    const checked = event.currentTarget.checked;
                    toggleCategorySelection(entry.id, event.shiftKey, checked);
                  }}
                  onChange={() => undefined}
                />
                {entry.irreversible ? (
                  <span className="settings-status settings-status--warning" data-irreversible="true">
                    <AlertTriangle size={12} aria-hidden="true" /> {t('Irreversible')}
                  </span>
                ) : (
                  <span className="settings-status">{t('Regenerable')}</span>
                )}
              </>
            }
            actions={
              <ActionButton
                danger={entry.irreversible}
                disabled={busy || (entry.bytes === 0 && entry.itemCount === 0)}
                onClick={() => requestDeleteSingle(entry)}
              >
                {t('Clean up')}
              </ActionButton>
            }
          />
        ))}
      </Group>

      {preview && preview.categories.length > 0 && (
        <Group title={t('Deletion preview')}>
          <div className="storage-deletion-preview" data-storage-preview>
            <p>
              {t('Selected cleanup frees {{size}} ({{count}} items).', {
                size: formatStorageBytes(preview.totalBytes),
                count: preview.totalItems,
              })}
            </p>
            {preview.hasIrreversible && (
              <p className="storage-irreversible-warning" role="alert">
                {t('Includes irreversible data that cannot be restored after deletion: {{names}}', {
                  names: preview.irreversibleCategories.map((entry) => t(entry.label)).join(', '),
                })}
              </p>
            )}
          </div>
        </Group>
      )}
    </div>
  );
}
