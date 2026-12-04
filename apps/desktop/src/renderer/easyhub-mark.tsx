import { EASYHUB_MARK_INK_VIEWBOX, EASYHUB_MARK_PATH } from '../shared/easyhub-mark-path';

/** The EasyHub logo mark (design/brand), filled with currentColor and cropped to its ink. */
export function EasyHubMark({ className, size }: { className?: string; size?: number }) {
  return (
    <svg className={className} width={size} height={size} viewBox={EASYHUB_MARK_INK_VIEWBOX} aria-hidden="true">
      <path d={EASYHUB_MARK_PATH} fill="currentColor" />
    </svg>
  );
}
