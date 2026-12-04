// The empty workspace is a quiet editor watermark: no pane,
// tabs, composer, actions, or product wordmark — just the brand mark and the
// small set of shortcuts that remain useful before a first task exists.
import type React from 'react';

import { EASYHUB_MARK_INK_VIEWBOX, EASYHUB_MARK_PATH } from '../shared/easyhub-mark-path';
import { t } from './i18n';
import { usePhoneSurfaceMarked } from './mobile-surface';
import { emptyStateHost } from './empty-state-host';

// The EasyHub mark in currentColor. Watermarks crop to the glyph bounds
// so the visible mark fills the box like a letterpress.
export function BrandTile({ crop = false }: { crop?: boolean } = {}): React.JSX.Element {
  return (
    <svg viewBox={crop ? EASYHUB_MARK_INK_VIEWBOX : '0 0 96 96'} role="presentation">
      <path d={EASYHUB_MARK_PATH} fill="currentColor" />
    </svg>
  );
}

export function WorkspaceEmptyState(): React.JSX.Element {
  const phone = usePhoneSurfaceMarked();
  return (
    <div className="workspace-empty mx-empty-state" ref={emptyStateHost} data-testid="workspace-empty">
      <div className="thread-welcome">
        <span className="welcome-logo" aria-hidden="true">
          <BrandTile crop />
        </span>
        {/* Product vocabulary has ONE Project concept — no
            "workspace" wording anywhere, including assistive labels. */}
        <h1 className="sr-only">EasyHub</h1>
        {/* The phone has no keyboard: the key list would be orphan labels. */}
        {!phone && (
          // biome-ignore lint/a11y/useAriaPropsSupportedByRole: labels the plain shortcuts container for assistive tech; adding a role would change semantics
          <div className="welcome-shortcuts" aria-label={t('Keyboard shortcuts')}>
            <div>
              <span>{t('New task')}</span>
              <span className="welcome-keys">
                <kbd>Ctrl</kbd>
                <i>+</i>
                <kbd>N</kbd>
              </span>
            </div>
            <div>
              <span>{t('Switch tab')}</span>
              <span className="welcome-keys">
                <kbd>Ctrl</kbd>
                <i>+</i>
                <kbd>←</kbd>
                <i>/</i>
                <kbd>→</kbd>
              </span>
            </div>
            <div>
              <span>{t('Sidebar')}</span>
              <span className="welcome-keys">
                <kbd>Ctrl</kbd>
                <i>+</i>
                <kbd>B</kbd>
              </span>
            </div>
            <div>
              <span>{t('Settings')}</span>
              <span className="welcome-keys">
                <kbd>Ctrl</kbd>
                <i>+</i>
                <kbd>,</kbd>
              </span>
            </div>
          </div>
        )}
      </div>
    </div>
  );
}
