import { LoaderCircle } from 'lucide-react';
import type { ComponentProps, SVGProps } from 'react';
import { EASYHUB_MARK_INK_VIEWBOX, EASYHUB_MARK_PATH } from '../shared/easyhub-mark-path';

type ProgressSpinnerProps = Omit<ComponentProps<typeof LoaderCircle>, 'ref'>;
type WindowLoadingMarkProps = SVGProps<SVGSVGElement> & {
  size?: number | string;
};

// desktop.css draws every lucide stroke with `vector-effect: non-scaling-stroke`,
// so stroke-width is already CSS pixels at any size. ONE value therefore holds
// the same optical line from the 14px tab spinner to the 24px pane loader.
const SPINNER_STROKE_WIDTH = 1;

export function ProgressSpinner({ className, size, strokeWidth, style, ...props }: ProgressSpinnerProps) {
  const opticalStrokeWidth = strokeWidth ?? SPINNER_STROKE_WIDTH;
  return (
    // The rotation runs on this HTML box, never on the <svg>: Chromium does not
    // hand a CSS animation on an SVG element to the compositor, so a spinning
    // <svg> re-ran style, paint and commit on the main thread every frame for
    // as long as it was mounted (measured: 58 main frames/s on an idle phone,
    // 0 once the same spin moved to an HTML wrapper). The glyph keeps its
    // class, so every caller's size/colour rule still lands on the <svg>.
    <span className="progress-spinner-turn spin">
      <LoaderCircle
        {...props}
        size={size}
        strokeWidth={opticalStrokeWidth}
        className={['progress-spinner', className].filter(Boolean).join(' ')}
        style={{ strokeWidth: opticalStrokeWidth, ...style }}
      />
    </span>
  );
}

// The brand loading mark belongs to full-surface covers — the cold-boot window
// and the conversation pane while its transcript loads.
// The mark holds still while a quiet light pulse runs through it.
export function WindowLoadingMark({ className, size = 24, style, ...props }: WindowLoadingMarkProps) {
  return (
    // biome-ignore lint/a11y/noSvgWithoutTitle: decorative loading mark; callers pass any aria-label/role through props.
    <svg
      {...props}
      viewBox={EASYHUB_MARK_INK_VIEWBOX}
      width={size}
      height={size}
      fill="none"
      className={['window-loading-mark', className].filter(Boolean).join(' ')}
      style={{ color: 'var(--mx-text-soft)', ...style }}
    >
      <path className="window-loading-mark-arc" d={EASYHUB_MARK_PATH} fill="currentColor" />
    </svg>
  );
}
