import assert from 'node:assert/strict';
import test from 'node:test';
import React, { act } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import {
  EASYHUB_RIBBON_GRADIENTS,
  EASYHUB_RIBBON_INK_VIEWBOX,
  EASYHUB_RIBBON_PATHS,
  EASYHUB_RIBBON_VIEWBOX,
} from '../shared/easyhub-ribbon';
import { BrandTile, WorkspaceEmptyState } from './WorkspaceEmptyState.tsx';
import { installTestDom } from './test-support/test-dom.mjs';

const escapeRegExp = (value) => value.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');

function assertRibbonMarkup(markup, viewBox) {
  assert.ok(markup.includes(`viewBox="${viewBox}"`), `viewBox ${viewBox}`);
  const gradientIds = [...markup.matchAll(/<linearGradient id="([^"]+)"/g)].map((match) => match[1]);
  assert.equal(gradientIds.length, EASYHUB_RIBBON_GRADIENTS.length);
  const mainId = gradientIds.find((id) => id.endsWith('-main'));
  assert.ok(mainId, 'every gradient id carries one instance prefix');
  const prefix = mainId.slice(0, -'-main'.length);
  for (const gradient of EASYHUB_RIBBON_GRADIENTS) {
    const id = `${prefix}-${gradient.id}`;
    const block = markup.match(
      new RegExp(`<linearGradient id="${escapeRegExp(id)}"[^>]*>([\\s\\S]*?)</linearGradient>`)
    );
    assert.ok(block, `gradient ${gradient.id}`);
    const stops = [...block[1].matchAll(/<stop [^>]*>/g)].map((match) => match[0]);
    assert.equal(stops.length, gradient.stops.length, `${gradient.id} stop count`);
    gradient.stops.forEach((stop, index) => {
      assert.ok(stops[index].includes(`offset="${stop.offset}"`), `${gradient.id} stop ${index} offset`);
      assert.ok(stops[index].includes(`stop-color="${stop.color}"`), `${gradient.id} stop ${index} color`);
      if (stop.opacity !== undefined) {
        assert.ok(stops[index].includes(`stop-opacity="${stop.opacity}"`), `${gradient.id} stop ${index} opacity`);
      }
    });
  }
  assert.equal((markup.match(/<path /g) ?? []).length, EASYHUB_RIBBON_PATHS.length);
  for (const path of EASYHUB_RIBBON_PATHS) {
    assert.ok(markup.includes(`d="${path.d}"`), 'path geometry from the generated ribbon data');
    if (path.fill) assert.ok(markup.includes(`fill="url(#${prefix}-${path.fill})"`), `fill ${path.fill}`);
    if (path.stroke) assert.ok(markup.includes(`stroke="url(#${prefix}-${path.stroke})"`), `stroke ${path.stroke}`);
  }
  assert.doesNotMatch(markup, /M32\.37|10 14\.8 76 66\.4|currentColor/, 'no old monochrome glyph');
}

test('BrandTile draws the generated ribbon data in both full and cropped boxes', () => {
  assertRibbonMarkup(renderToStaticMarkup(React.createElement(BrandTile)), EASYHUB_RIBBON_VIEWBOX);
  assertRibbonMarkup(renderToStaticMarkup(React.createElement(BrandTile, { crop: true })), EASYHUB_RIBBON_INK_VIEWBOX);
});

test('the empty workspace watermark is the cropped ribbon brand tile', async () => {
  const { root, document, restore } = installTestDom(null, {
    rootId: 'root',
    expose: ['navigator', 'HTMLElement', 'HTMLInputElement', 'Node', 'Element', 'KeyboardEvent', 'MutationObserver'],
  });
  try {
    await act(async () => root.render(React.createElement(WorkspaceEmptyState)));
    const svg = document.querySelector('.welcome-logo svg');
    assert.ok(svg, 'welcome logo renders an inline svg');
    assert.equal(svg.getAttribute('viewBox'), EASYHUB_RIBBON_INK_VIEWBOX);
    assertRibbonMarkup(svg.outerHTML, EASYHUB_RIBBON_INK_VIEWBOX);
  } finally {
    await act(async () => root.unmount());
    restore();
  }
});
