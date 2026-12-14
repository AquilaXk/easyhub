export type ThemePalette = Record<string, string>;

export interface ThemeRegistryEntry {
  readonly id: string;
  readonly label: string;
  readonly description: string;
  readonly palette: ThemePalette;
}

export const DEFAULT_THEME_ID: 'basic';
export const THEME_ALIASES: Readonly<Record<string, string>>;
export const basicPalette: ThemePalette;
export const basePalette: ThemePalette;
export const THEME_REGISTRY: Readonly<Record<string, ThemeRegistryEntry>>;
export const THEME_ORDER: readonly string[];
