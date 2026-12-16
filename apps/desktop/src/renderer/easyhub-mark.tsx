import { Fragment, useId } from 'react';
import { EASYHUB_RIBBON_GRADIENTS, EASYHUB_RIBBON_INK_VIEWBOX, EASYHUB_RIBBON_PATHS } from '../shared/easyhub-ribbon';

/** The ribbon EH artwork from design/brand/easyhub-ribbon.svg, with gradient
 *  IDs namespaced per instance so several marks can share one document. */
export function EasyHubRibbonContent({ className }: { className?: string }) {
  const uid = useId().replace(/[^a-zA-Z0-9_-]/g, '');
  const id = (key: string) => `${uid}-${key}`;
  return (
    <Fragment>
      <defs>
        {EASYHUB_RIBBON_GRADIENTS.map((gradient) => (
          <linearGradient
            key={gradient.id}
            id={id(gradient.id)}
            x1={gradient.x1}
            y1={gradient.y1}
            x2={gradient.x2}
            y2={gradient.y2}
            gradientUnits="userSpaceOnUse"
          >
            {gradient.stops.map((stop) => (
              <stop key={stop.offset} offset={stop.offset} stopColor={stop.color} stopOpacity={stop.opacity} />
            ))}
          </linearGradient>
        ))}
      </defs>
      <g className={className}>
        {EASYHUB_RIBBON_PATHS.map((path) => (
          <path
            key={path.d}
            d={path.d}
            fill={path.fill ? `url(#${id(path.fill)})` : undefined}
            stroke={path.stroke ? `url(#${id(path.stroke)})` : undefined}
            strokeWidth={path.strokeWidth}
            strokeLinecap={path.strokeLinecap}
          />
        ))}
      </g>
    </Fragment>
  );
}

/** The EasyHub ribbon mark, cropped to its ink. */
export function EasyHubMark({ className, size }: { className?: string; size?: number }) {
  return (
    <svg
      className={className}
      width={size}
      height={size}
      viewBox={EASYHUB_RIBBON_INK_VIEWBOX}
      fill="none"
      aria-hidden="true"
    >
      <EasyHubRibbonContent />
    </svg>
  );
}
