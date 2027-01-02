// Settings → Storage: breakdown model, deletion preview with explicit
// irreversible markers, and formatting helpers.

export type StorageCategoryId = 'conversations' | 'media' | 'checkpoints' | 'worktrees' | 'caches';

export interface StorageCategoryEntry {
  id: StorageCategoryId;
  label: string;
  description: string;
  bytes: number;
  itemCount: number;
  /** True when deleting items in this category cannot be undone or regenerated. */
  irreversible: boolean;
  /** Short warning explaining what is permanently lost when deleted. */
  irreversibleNote?: string;
}

export interface StorageDeletionPreview {
  categories: StorageCategoryEntry[];
  totalBytes: number;
  totalItems: number;
  irreversibleCategories: StorageCategoryEntry[];
  hasIrreversible: boolean;
}

export interface StorageSelectionState {
  selected: ReadonlySet<StorageCategoryId>;
  anchorId: StorageCategoryId | null;
}

/**
 * Toggles a storage cleanup row with Shift-click range support.
 * When Shift is held, derives the target checked state from `!current.selected.has(targetId)`
 * so Shift-clicking an already-checked row cleanly UNCHECKS the entire inclusive range
 * between `anchorId` and `targetId`, and Shift-clicking an unchecked row checks the range.
 */
export function applyStorageSelectionToggle(
  orderedIds: readonly StorageCategoryId[],
  current: StorageSelectionState,
  targetId: StorageCategoryId,
  shiftKey: boolean,
  explicitChecked?: boolean
): StorageSelectionState {
  const next = new Set(current.selected);
  const nextChecked = typeof explicitChecked === 'boolean' ? explicitChecked : !next.has(targetId);
  const targetIndex = orderedIds.indexOf(targetId);
  const anchorIndex = current.anchorId ? orderedIds.indexOf(current.anchorId) : -1;

  if (shiftKey && anchorIndex >= 0 && targetIndex >= 0) {
    const start = Math.min(anchorIndex, targetIndex);
    const end = Math.max(anchorIndex, targetIndex);
    for (let index = start; index <= end; index += 1) {
      const id = orderedIds[index];
      if (nextChecked) next.add(id);
      else next.delete(id);
    }
    return { selected: next, anchorId: current.anchorId };
  }

  if (nextChecked) next.add(targetId);
  else next.delete(targetId);
  return { selected: next, anchorId: targetId };
}

export function formatStorageBytes(bytes: number): string {
  const safe = Number.isFinite(bytes) && bytes > 0 ? bytes : 0;
  if (safe < 1024) return `${Math.round(safe)} B`;
  const units = ['KB', 'MB', 'GB', 'TB'];
  let value = safe / 1024;
  let unit = 0;
  while (value >= 1024 && unit < units.length - 1) {
    value /= 1024;
    unit += 1;
  }
  const digits = value >= 100 ? 0 : value >= 10 ? 1 : 2;
  return `${value.toFixed(digits)} ${units[unit]}`;
}

export function buildStorageDeletionPreview(
  entries: readonly StorageCategoryEntry[],
  selectedIds?: readonly StorageCategoryId[]
): StorageDeletionPreview {
  const selected = selectedIds ? new Set(selectedIds) : null;
  const categories = entries.filter(
    (entry) => (selected === null || selected.has(entry.id)) && (entry.bytes > 0 || entry.itemCount > 0)
  );
  const irreversibleCategories = categories.filter((entry) => entry.irreversible);
  return {
    categories,
    totalBytes: categories.reduce((sum, entry) => sum + Math.max(0, entry.bytes), 0),
    totalItems: categories.reduce((sum, entry) => sum + Math.max(0, entry.itemCount), 0),
    irreversibleCategories,
    hasIrreversible: irreversibleCategories.length > 0,
  };
}

export function defaultStorageCategories(raw?: Record<string, unknown> | null): StorageCategoryEntry[] {
  const readBytes = (key: string) => {
    const val = Number((raw?.[key] as { bytes?: unknown } | undefined)?.bytes ?? raw?.[`${key}Bytes`] ?? 0);
    return Number.isFinite(val) && val > 0 ? val : 0;
  };
  const readCount = (key: string) => {
    const val = Number((raw?.[key] as { count?: unknown } | undefined)?.count ?? raw?.[`${key}Count`] ?? 0);
    return Number.isFinite(val) && val > 0 ? val : 0;
  };
  return [
    {
      id: 'caches',
      label: 'Caches and temporary previews',
      description: 'Rendered document previews, media thumbnails, and temporary caches.',
      bytes: readBytes('caches'),
      itemCount: readCount('caches'),
      irreversible: false,
    },
    {
      id: 'checkpoints',
      label: 'Project checkpoints',
      description: 'Saved file recovery snapshots created before tool edits.',
      bytes: readBytes('checkpoints'),
      itemCount: readCount('checkpoints'),
      irreversible: true,
      irreversibleNote: 'Deleted checkpoints cannot be recovered to undo past edits.',
    },
    {
      id: 'worktrees',
      label: 'Managed Git worktrees',
      description: 'Isolated branch checkouts created for tasks.',
      bytes: readBytes('worktrees'),
      itemCount: readCount('worktrees'),
      irreversible: true,
      irreversibleNote: 'Uncommitted files inside removed worktrees are permanently deleted.',
    },
    {
      id: 'media',
      label: 'Generated media and attachments',
      description: 'Studio outputs, saved screenshots, and pasted attachments.',
      bytes: readBytes('media'),
      itemCount: readCount('media'),
      irreversible: true,
      irreversibleNote: 'Removed local media files cannot be restored unless backed up.',
    },
    {
      id: 'conversations',
      label: 'Archived conversations',
      description: 'Transcript history for archived local sessions.',
      bytes: readBytes('conversations'),
      itemCount: readCount('conversations'),
      irreversible: true,
      irreversibleNote: 'Archived transcripts and logs are permanently erased.',
    },
  ];
}
