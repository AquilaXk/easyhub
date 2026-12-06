import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';

const read = (path) => readFileSync(new URL(path, import.meta.url), 'utf8');
const ruleBody = (css, selector) => {
  const escaped = selector.replace(/[.>*[\]()]/g, '\\$&').replace(/\s+/g, '\\s+');
  const match = css.match(new RegExp(`(?:^|\\n|,)\\s*${escaped}\\s*(?:,[^{]*)?\\{([^}]*)\\}`));
  assert.ok(match, `missing rule ${selector}`);
  return match[1];
};
const px = (body, prop) => {
  const match = body.match(new RegExp(`(?:^|[\\s;])${prop}:\\s*(\\d+)px`));
  assert.ok(match, `missing ${prop}`);
  return Number(match[1]);
};

test('a session entry cover draws the brand mark at the New Task watermark size', () => {
  const surface = ruleBody(read('./desktop/18-surface-states.css'), '.pane-surface-cover .window-loading-mark');
  const watermark = ruleBody(read('./desktop/12-transcript.css'), '.thread-welcome-task .welcome-logo');
  assert.equal(px(surface, 'width'), px(watermark, 'width'), 'entry mark matches the New Task logo width');
  assert.equal(px(surface, 'height'), px(watermark, 'height'), 'entry mark matches the New Task logo height');
  assert.ok(px(surface, 'width') > 40, 'the 40px boot-size mark no longer stands in for the pane cover');
});

test('empty workspace and secondary watermarks stay at compact emblem scale with matching handoff opacity', () => {
  const transcriptCss = read('./desktop/12-transcript.css');
  const studioCss = read('./desktop/19-studio.css');
  const workspace = ruleBody(transcriptCss, '.welcome-logo');
  const secondary = ruleBody(transcriptCss, '.thread-welcome-task .welcome-logo');

  const workspaceWidth = px(workspace, 'width');
  const workspaceHeight = px(workspace, 'height');
  const secondaryWidth = px(secondary, 'width');
  const secondaryHeight = px(secondary, 'height');

  assert.equal(workspaceWidth, workspaceHeight, 'empty workspace watermark box stays square');
  assert.equal(secondaryWidth, secondaryHeight, 'secondary empty surface watermark box stays square');
  assert.ok(secondaryWidth > 40 && secondaryWidth <= 72, 'secondary watermark stays compact above the 40px boot mark');
  assert.ok(
    workspaceWidth > secondaryWidth && workspaceWidth <= 96,
    'empty workspace watermark steps slightly above secondary panes without returning to oversized letterpress scale'
  );

  const logoOpacity = workspace.match(/(?:^|[\s;])opacity:\s*([0-9.]+)/)?.[1];
  const handoffMatch = studioCss.match(/@keyframes\s+desktop-boot-brand-in\s*\{[\s\S]*?\bto\s*\{([^}]*)\}/);
  const handoffOpacity = handoffMatch?.[1]?.match(/(?:^|[\s;])opacity:\s*([0-9.]+)/)?.[1];
  assert.ok(logoOpacity, 'missing .welcome-logo opacity');
  assert.equal(handoffOpacity, logoOpacity, 'boot brand handoff ends at the watermark opacity without a jump');
});
