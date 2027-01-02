import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import { contrastRatio, plateTones } from '../skin-color';
import { findPresetTheme, isPresetThemeId, listPresetThemes, PRESET_THEMES } from './preset-themes';
import { parseThemeFile, resolveTheme, THEME_ROLES } from './theme-file';
import { themeTokens } from './theme-tokens';

const EXPECTED_PRESETS = [
  'Catppuccin Mocha',
  'Catppuccin Latte',
  'Dracula',
  'Alucard',
  'Everforest Dark',
  'Everforest Light',
  'Gruvbox Dark',
  'Gruvbox Light',
  'Kanagawa',
  'Nord',
  'One Dark',
  'One Light',
  'Rosé Pine',
  'Solarized Dark',
  'Solarized Light',
  'Tokyo Night',
];

test('ships all 16 MIT community color theme presets with unique ids and valid easyhub-theme/v1 files', () => {
  assert.equal(PRESET_THEMES.length, 16);
  assert.deepEqual(
    listPresetThemes().map((p) => p.name),
    EXPECTED_PRESETS
  );
  const ids = new Set(PRESET_THEMES.map((p) => p.id));
  assert.equal(ids.size, PRESET_THEMES.length);
  for (const preset of PRESET_THEMES) {
    assert.equal(preset.license, 'MIT');
    assert.equal(isPresetThemeId(preset.id), true);
    assert.equal(findPresetTheme(preset.id), preset);
    const parsed = parseThemeFile(preset.source);
    assert.equal(parsed.ok, true, `${preset.name}: ${JSON.stringify(parsed)}`);
    if (parsed.ok) {
      assert.deepEqual(parsed.warnings, [], `${preset.name} should have no warnings`);
      assert.equal(parsed.theme.appearance, preset.appearance);
      for (const role of THEME_ROLES) {
        assert.ok(parsed.theme.roles[role]?.[preset.appearance], `${preset.name} missing role ${role}`);
      }
    }
  }
  assert.equal(isPresetThemeId('theme-custom-1'), false);
  assert.equal(isPresetThemeId(null), false);
});

test('all 16 presets meet WCAG 4.5:1 contrast for text, muted, reply-bold, badges/accent, and warning/danger/success without adjustments', () => {
  for (const preset of PRESET_THEMES) {
    const parsed = parseThemeFile(preset.source);
    assert.equal(parsed.ok, true, preset.name);
    if (!parsed.ok) continue;
    const resolved = resolveTheme(parsed.theme, preset.appearance);
    assert.deepEqual(resolved.adjustments, [], `${preset.name} should pass 4.5:1 natively without adjustments`);
    const c = resolved.colors;
    const checks = [
      ['text on background', c.text, c.background],
      ['text on surface', c.text, c.surface],
      ['text on surface-raised', c.text, c['surface-raised']],
      ['text on sidebar', c.text, c.sidebar],
      ['text on user-bubble', c.text, c['user-bubble']],
      ['text-muted on background', c['text-muted'], c.background],
      ['text-muted on surface', c['text-muted'], c.surface],
      ['text-muted on sidebar', c['text-muted'], c.sidebar],
      ['reply-bold on background', c['reply-bold'], c.background],
      ['reply-bold on surface', c['reply-bold'], c.surface],
      ['reply-bold on user-bubble', c['reply-bold'], c['user-bubble']],
      ['accent on background', c.accent, c.background],
      ['link on background', c.link, c.background],
      ['link on user-bubble', c.link, c['user-bubble']],
      ['accent-text on accent-fill (badge)', c['accent-text'], c['accent-fill']],
      ['danger on background', c.danger, c.background],
      ['warning on background', c.warning, c.background],
      ['success on background', c.success, c.background],
      ['code-text on code-background', c['code-text'], c['code-background']],
      ['terminal-text on terminal-background', c['terminal-text'], c['terminal-background']],
    ];
    for (const [label, fg, bg] of checks) {
      const ratio = contrastRatio(fg, bg);
      assert.ok(ratio >= 4.5, `${preset.name} ${label}: ${fg} on ${bg} = ${ratio.toFixed(2)}:1 (< 4.5:1)`);
    }
    const tokens = themeTokens(resolved);
    assert.ok(
      tokens.some((entry) => entry.token === '--mx-reply-bold' && entry.value === c['reply-bold']),
      `${preset.name} maps reply-bold to --mx-reply-bold`
    );
  }
});

test('light skin CSS enforces >= 4.5:1 semantic warning/badge contrast and renders skin backdrop without Mica', () => {
  const skinCss = readFileSync(new URL('../desktop/33-skin.css', import.meta.url), 'utf8');
  const tokensCss = readFileSync(new URL('../desktop/01-tokens.css', import.meta.url), 'utf8');
  assert.doesNotMatch(skinCss, /\[data-window-material="mica"\]/, 'skin visibility must not be gated on Mica');
  assert.match(skinCss, /html\[data-easyhub-skin\] body::before \{[^}]*background: var\(--mx-skin-image\)/);
  assert.match(skinCss, /html\[data-easyhub-skin\] \{[^}]*--mx-shell-base: transparent;/);
  assert.match(skinCss, /--mx-reply-bold:\s*var\(--mx-skin-ink\);/);
  assert.match(
    skinCss,
    /:root\[data-easyhub-skin\]\[data-easyhub-theme\]\[data-easyhub-skin-plate="light"\]/,
    'light skin plate semantic inks apply regardless of app dark/light theme'
  );
  // Verify light-skin semantic tokens hold >= 4.5:1 against light plate tint.
  const lightPlateTint = plateTones('light', 'light', { hue: 210, sat: 20 }).tint;
  for (const token of [
    '--mx-tone-light-text-accent',
    '--mx-tone-light-danger',
    '--mx-tone-light-warning',
    '--mx-tone-light-success',
  ]) {
    const match = tokensCss.match(new RegExp(`${token}:\\s*(#[0-9a-fA-F]{6})`));
    assert.ok(match, `missing ${token}`);
    const ratio = contrastRatio(match[1], lightPlateTint);
    assert.ok(ratio >= 4.5, `${token} (${match[1]}) on light skin plate (${lightPlateTint}) = ${ratio.toFixed(2)}:1`);
  }
});
