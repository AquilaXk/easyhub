// The empty workspace is a quiet editor watermark: no pane,
// tabs, composer, actions, or product wordmark — just the brand mark and the
// small set of shortcuts that remain useful before a first task exists.
import type React from 'react';
import { useId } from 'react';

import { t } from './i18n';
import { usePhoneSurfaceMarked } from './mobile-surface';
import { emptyStateHost } from './empty-state-host';

const RIBBON_VIEWBOX = '0 0 512 512';
// WHY: The optical highlight strokes end at the path bounds; pad the cropped
// box by 1 unit so their round caps are not clipped.
const RIBBON_INK_VIEWBOX = '73 109 366 294';

// The ribbon EH artwork from design/brand/easyhub-ribbon.svg. Its gradient
// cannot collapse into currentColor, so the watermark carries its own paint
// definitions and the box opacity sets its quiet weight.
export function BrandTile({ crop = false }: { crop?: boolean } = {}): React.JSX.Element {
  const uid = useId().replace(/[^a-zA-Z0-9_-]/g, '');
  const main = `${uid}-main`;
  const mid = `${uid}-mid`;
  const leftTop = `${uid}-left-top`;
  const leftBottom = `${uid}-left-bottom`;
  const rightTop = `${uid}-right-top`;
  const rightBottom = `${uid}-right-bottom`;
  const edge = `${uid}-edge`;
  return (
    <svg viewBox={crop ? RIBBON_INK_VIEWBOX : RIBBON_VIEWBOX} fill="none" role="presentation">
      <defs>
        <linearGradient id={main} x1="74" y1="256" x2="438" y2="256" gradientUnits="userSpaceOnUse">
          <stop offset="0%" stopColor="#4F46E5" />
          <stop offset="28%" stopColor="#1E7CF5" />
          <stop offset="50%" stopColor="#06C8F4" />
          <stop offset="68%" stopColor="#76D0A0" />
          <stop offset="80%" stopColor="#F6B21D" />
          <stop offset="100%" stopColor="#F95715" />
        </linearGradient>
        <linearGradient id={mid} x1="74" y1="256" x2="270" y2="256" gradientUnits="userSpaceOnUse">
          <stop offset="0%" stopColor="#4F46E5" />
          <stop offset="45%" stopColor="#1B7FF5" />
          <stop offset="100%" stopColor="#06D6FA" />
        </linearGradient>
        <linearGradient id={leftTop} x1="176" y1="160" x2="262" y2="160" gradientUnits="userSpaceOnUse">
          <stop offset="0%" stopColor="#1E3A9A" stopOpacity="0" />
          <stop offset="55%" stopColor="#1E3A9A" stopOpacity="0.38" />
          <stop offset="100%" stopColor="#0C236B" stopOpacity="0.62" />
        </linearGradient>
        <linearGradient id={leftBottom} x1="176" y1="352" x2="262" y2="352" gradientUnits="userSpaceOnUse">
          <stop offset="0%" stopColor="#1E3A9A" stopOpacity="0" />
          <stop offset="55%" stopColor="#1E3A9A" stopOpacity="0.38" />
          <stop offset="100%" stopColor="#0C236B" stopOpacity="0.62" />
        </linearGradient>
        <linearGradient id={rightTop} x1="340" y1="230" x2="438" y2="120" gradientUnits="userSpaceOnUse">
          <stop offset="0%" stopColor="#B91C1C" stopOpacity="0.42" />
          <stop offset="60%" stopColor="#EA580C" stopOpacity="0.22" />
          <stop offset="100%" stopColor="#FB923C" stopOpacity="0" />
        </linearGradient>
        <linearGradient id={rightBottom} x1="340" y1="282" x2="438" y2="392" gradientUnits="userSpaceOnUse">
          <stop offset="0%" stopColor="#B91C1C" stopOpacity="0.42" />
          <stop offset="60%" stopColor="#EA580C" stopOpacity="0.22" />
          <stop offset="100%" stopColor="#FB923C" stopOpacity="0" />
        </linearGradient>
        <linearGradient id={edge} x1="185" y1="110" x2="355" y2="256" gradientUnits="userSpaceOnUse">
          <stop offset="0%" stopColor="#FFFFFF" stopOpacity="0" />
          <stop offset="48%" stopColor="#FFFFFF" stopOpacity="0.3" />
          <stop offset="100%" stopColor="#FFFFFF" stopOpacity="0" />
        </linearGradient>
      </defs>
      <path
        d="M 99 231 L 234 231 C 240 231 244 228 247 224 L 273 256 L 247 288 C 244 284 240 281 234 281 L 99 281 A 25 25 0 0 1 99 231 Z"
        fill={`url(#${mid})`}
      />
      <path
        d="M 74 110 L 202 110 C 264 110 294 148 298 198 C 301 223 314 231 340 231 C 374 231 388 214 388 180 L 388 164 C 388 130 409 110 438 110 L 438 402 C 409 402 388 382 388 348 L 388 332 C 388 298 374 281 340 281 C 314 281 301 289 298 314 C 294 364 264 402 202 402 L 74 402 C 74 374 96 352 124 352 L 202 352 C 234 352 252 334 256 304 L 304 256 L 256 208 C 252 178 234 160 202 160 L 124 160 C 96 160 74 138 74 110 Z"
        fill={`url(#${main})`}
      />
      <path
        d="M 168 110 C 226 112 258 144 262 196 L 256 208 C 252 178 234 160 202 160 L 168 160 Z"
        fill={`url(#${leftTop})`}
      />
      <path
        d="M 168 402 C 226 400 258 368 262 316 L 256 304 C 252 334 234 352 202 352 L 168 352 Z"
        fill={`url(#${leftBottom})`}
      />
      <path
        d="M 340 231 C 374 231 388 214 388 180 L 388 164 C 388 130 409 110 438 110 L 438 156 C 424 198 394 228 340 231 Z"
        fill={`url(#${rightTop})`}
      />
      <path
        d="M 340 281 C 374 281 388 298 388 332 L 388 348 C 388 382 409 402 438 402 L 438 356 C 424 314 394 284 340 281 Z"
        fill={`url(#${rightBottom})`}
      />
      <path
        d="M 184 110 C 234 112 260 154 274 202 C 284 226 306 231 340 231"
        stroke={`url(#${edge})`}
        strokeWidth="2"
        strokeLinecap="round"
      />
      <path
        d="M 184 402 C 234 400 260 358 274 310 C 284 286 306 281 340 281"
        stroke={`url(#${edge})`}
        strokeWidth="2"
        strokeLinecap="round"
      />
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
