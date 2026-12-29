// Project settings → Checkpoints: displays checkpoint storage footprint and
// provides a confirmed "Clear all" action.
import { Trash2 } from 'lucide-react';
import { useState } from 'react';

import { t } from '../i18n';
import { ActionButton, Group } from './capability-controls';
import { formatStorageBytes } from './storage-model';

export interface CheckpointsSectionProps {
  projectPath: string;
  checkpointCount: number;
  storageBytes: number;
  disabled?: boolean;
  onConfirmClearAll(): Promise<boolean>;
  onClearAll(projectPath: string): Promise<void>;
}

export function CheckpointsSection({
  projectPath,
  checkpointCount,
  storageBytes,
  disabled = false,
  onConfirmClearAll,
  onClearAll,
}: CheckpointsSectionProps) {
  const [clearing, setClearing] = useState(false);
  const [error, setError] = useState('');

  const handleClearAll = async () => {
    if (clearing || disabled || (checkpointCount === 0 && storageBytes === 0)) return;
    setError('');
    const approved = await onConfirmClearAll();
    if (!approved) return;
    setClearing(true);
    try {
      await onClearAll(projectPath);
    } catch (reason) {
      setError(reason instanceof Error ? reason.message : t('Could not clear checkpoints.'));
    } finally {
      setClearing(false);
    }
  };

  return (
    <Group title={t('Checkpoints')} description={t('Recovery snapshots saved for this project before file edits.')}>
      <div className="easyhub-settings__row" data-project-checkpoints={projectPath}>
        <div className="easyhub-settings__copy">
          <span className="easyhub-settings__row-title">{t('Checkpoint storage')}</span>
          <span className="easyhub-settings__row-desc" data-checkpoints-size>
            {t('{{size}} across {{count}} checkpoints', {
              size: formatStorageBytes(storageBytes),
              count: checkpointCount,
            })}
          </span>
        </div>
        <div className="settings-row-control">
          <ActionButton
            danger
            disabled={disabled || clearing || (checkpointCount === 0 && storageBytes === 0)}
            onClick={() => void handleClearAll()}
          >
            <Trash2 size={14} aria-hidden="true" /> {clearing ? t('Clearing…') : t('Clear all')}
          </ActionButton>
        </div>
      </div>
      {error && (
        <p className="settings-error" role="alert">
          {error}
        </p>
      )}
    </Group>
  );
}
