import assert from 'node:assert/strict';
import test from 'node:test';

import { buildLinearSvgPath, buildMonotoneXSvgPath } from './svg-monotone-path.ts';

test('buildLinearSvgPath handles empty, single-point, and multi-point polylines with rounding', () => {
  assert.equal(buildLinearSvgPath([]), '');
  assert.equal(buildLinearSvgPath([[10, 20]]), 'M10,20Z');
  assert.equal(
    buildLinearSvgPath([
      [0, 100],
      [12.34, 45.67],
      [50, -0.01],
    ]),
    'M0,100L12.3,45.7L50,0'
  );
});

test('buildMonotoneXSvgPath produces overshoot-free Steffen cubic Hermite paths', () => {
  assert.equal(buildMonotoneXSvgPath([]), '');
  assert.equal(buildMonotoneXSvgPath([[10, 20]]), 'M10,20Z');
  assert.equal(
    buildMonotoneXSvgPath([
      [10, 20],
      [50, 80],
    ]),
    'M10,20L50,80'
  );
  // Flat plateau followed by jump must keep zero slope at extrema (no overshoot).
  assert.equal(
    buildMonotoneXSvgPath([
      [0, 0],
      [10, 50],
      [20, 50],
      [30, 10],
    ]),
    'M0,0C3.3,25,6.7,50,10,50C13.3,50,16.7,50,20,50C23.3,50,26.7,30,30,10'
  );
  // Reversed (strictly decreasing X) curves mirror forward tangents exactly (used for QuotaTrend area lower edges).
  assert.equal(
    buildMonotoneXSvgPath([
      [30, 10],
      [20, 50],
      [10, 50],
      [0, 0],
    ]),
    'M30,10C26.7,30,23.3,50,20,50C16.7,50,13.3,50,10,50C6.7,50,3.3,25,0,0'
  );
  // Consecutive duplicate points collapse without producing NaN.
  const deduped = buildMonotoneXSvgPath([
    [0, 100],
    [100, 95],
    [100, 95],
    [200, 20],
  ]);
  assert.equal(deduped.includes('NaN'), false);
  assert.ok(deduped.startsWith('M0,100C'));
});
