/**
 * Clean-room SVG path serialization for polylines and Steffen (1990) monotonic
 * cubic Hermite curves ("A simple method for monotonic interpolation in one
 * dimension", Astronomy & Astrophysics 239, 443–450).
 */

export type Point2D = readonly [number, number];

function formatCoord(value: number, scale: number): string {
  const rounded = Math.round(value * scale) / scale;
  return String(Object.is(rounded, -0) ? 0 : rounded);
}

function signNonZero(value: number): number {
  return value < 0 ? -1 : 1;
}

/**
 * Steffen (1990) interior tangent at `(x1, y1)` given adjacent intervals
 * `(x0, y0) -> (x1, y1) -> (x2, y2)` and their secants `s0`, `s1`.
 */
function interiorSlope(h0: number, h1: number, s0: number, s1: number): number {
  const sum = h0 + h1;
  if (sum === 0) return 0;
  const p = (s0 * h1 + s1 * h0) / sum;
  return (signNonZero(s0) + signNonZero(s1)) * Math.min(Math.abs(s0), Math.abs(s1), 0.5 * Math.abs(p)) || 0;
}

/**
 * One-sided endpoint tangent from a single interval `(h, s)` and the adjacent
 * interior tangent `t`.
 */
function endpointSlope(h: number, s: number, t: number): number {
  return h ? (3 * s - t) / 2 : t;
}

/** Serializes a straight SVG polyline (`M...L...`), rounded to `digits` decimals. */
export function buildLinearSvgPath(points: readonly Point2D[], digits = 1): string {
  if (points.length === 0) return '';
  const scale = 10 ** digits;
  let path = `M${formatCoord(points[0]![0], scale)},${formatCoord(points[0]![1], scale)}`;
  if (points.length === 1) return `${path}Z`;
  for (let i = 1; i < points.length; i += 1) {
    const [x, y] = points[i]!;
    path += `L${formatCoord(x, scale)},${formatCoord(y, scale)}`;
  }
  return path;
}

/**
 * Serializes a monotonic-X cubic Hermite SVG path (`M...C...`), preventing
 * overshoot between consecutive sample points. Rounded to `digits` decimals.
 */
export function buildMonotoneXSvgPath(points: readonly Point2D[], digits = 1): string {
  if (points.length === 0) return '';
  const scale = 10 ** digits;

  // Collapse immediately repeated points so zero-length segments do not distort tangents.
  const deduped: Point2D[] = [points[0]!];
  for (let i = 1; i < points.length; i += 1) {
    const prev = deduped[deduped.length - 1]!;
    const curr = points[i]!;
    if (curr[0] !== prev[0] || curr[1] !== prev[1]) {
      deduped.push(curr);
    }
  }

  const n = deduped.length;
  const [xStart, yStart] = deduped[0]!;
  let path = `M${formatCoord(xStart, scale)},${formatCoord(yStart, scale)}`;
  if (n === 1) return `${path}Z`;
  if (n === 2) {
    const [xEnd, yEnd] = deduped[1]!;
    return `${path}L${formatCoord(xEnd, scale)},${formatCoord(yEnd, scale)}`;
  }

  const h = new Float64Array(n - 1);
  const s = new Float64Array(n - 1);
  for (let i = 0; i < n - 1; i += 1) {
    const dx = deduped[i + 1]![0] - deduped[i]![0];
    h[i] = dx;
    s[i] = dx === 0 ? 0 : (deduped[i + 1]![1] - deduped[i]![1]) / dx;
  }

  const slopes = new Float64Array(n);
  for (let i = 1; i < n - 1; i += 1) {
    slopes[i] = interiorSlope(h[i - 1]!, h[i]!, s[i - 1]!, s[i]!);
  }
  slopes[0] = endpointSlope(h[0]!, s[0]!, slopes[1]!);
  slopes[n - 1] = endpointSlope(h[n - 2]!, s[n - 2]!, slopes[n - 2]!);

  for (let i = 0; i < n - 1; i += 1) {
    const [x0, y0] = deduped[i]!;
    const [x1, y1] = deduped[i + 1]!;
    const dx = (x1 - x0) / 3;
    const t0 = slopes[i]!;
    const t1 = slopes[i + 1]!;
    path += `C${formatCoord(x0 + dx, scale)},${formatCoord(y0 + dx * t0, scale)},${formatCoord(x1 - dx, scale)},${formatCoord(y1 - dx * t1, scale)},${formatCoord(x1, scale)},${formatCoord(y1, scale)}`;
  }
  return path;
}
