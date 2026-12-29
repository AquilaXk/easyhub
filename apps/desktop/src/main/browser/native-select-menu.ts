/** Renders native HTML `<select>` and `<input list="...">` datalist popups as
 *  Electron app menus for offscreen/pixel-presented browser pages where OS
 *  dropdown popups cannot paint over the shell. */
import type { BrowserWindow, MenuItemConstructorOptions, WebContents } from 'electron';

export interface NativePopupOption {
  index: number;
  label: string;
  value: string;
  disabled: boolean;
  selected: boolean;
  group?: string;
}

export interface NativePopupControl {
  kind: 'select' | 'datalist';
  options: NativePopupOption[];
  rect: { x: number; y: number; width: number; height: number };
}

const MAX_POPUP_OPTIONS = 250;
const MAX_LABEL_CHARS = 160;
const NATIVE_POPUP_WORLD = 1_198;

/** Page-side probe: inspects the element at CSS `(x, y)` and returns its
 *  `<select>` or `<input list>` datalist options if it opens a native popup. */
export function probeNativePopupScript(x: number, y: number): string {
  const cx = Number.isFinite(x) ? x : -1;
  const cy = Number.isFinite(y) ? y : -1;
  return `(() => {
    const el = document.elementFromPoint(${cx}, ${cy});
    if (!el) return null;
    const select = el.closest ? el.closest('select') : null;
    if (select instanceof HTMLSelectElement && !select.disabled && !select.multiple && (select.size || 0) <= 1) {
      const rect = select.getBoundingClientRect();
      const options = [];
      for (let i = 0; i < select.options.length && options.length < ${MAX_POPUP_OPTIONS}; i += 1) {
        const opt = select.options[i];
        const parent = opt.parentElement;
        const group = parent && parent.tagName === 'OPTGROUP' ? String(parent.label || '').slice(0, ${MAX_LABEL_CHARS}) : undefined;
        options.push({
          index: i,
          label: String(opt.label || opt.textContent || opt.value || '').trim().slice(0, ${MAX_LABEL_CHARS}),
          value: String(opt.value || ''),
          disabled: Boolean(opt.disabled || (parent && parent.tagName === 'OPTGROUP' && parent.disabled)),
          selected: Boolean(opt.selected),
          ...(group ? { group } : {}),
        });
      }
      return { kind: 'select', options, rect: { x: rect.left, y: rect.bottom, width: rect.width, height: rect.height } };
    }
    const input = el.closest ? el.closest('input[list]') : null;
    if (input instanceof HTMLInputElement && !input.disabled && !input.readOnly && input.list) {
      const rect = input.getBoundingClientRect();
      const current = String(input.value || '');
      const options = [];
      for (let i = 0; i < input.list.options.length && options.length < ${MAX_POPUP_OPTIONS}; i += 1) {
        const opt = input.list.options[i];
        if (opt.disabled) continue;
        const value = String(opt.value || opt.textContent || '').trim();
        if (!value) continue;
        const label = String(opt.label || value).trim().slice(0, ${MAX_LABEL_CHARS});
        options.push({
          index: i,
          label: label !== value ? label + ' — ' + value.slice(0, ${MAX_LABEL_CHARS}) : label,
          value,
          disabled: false,
          selected: value === current,
        });
      }
      if (!options.length) return null;
      return { kind: 'datalist', options, rect: { x: rect.left, y: rect.bottom, width: rect.width, height: rect.height } };
    }
    return null;
  })()`;
}

/** Page-side apply script: applies the chosen `<select>` index or `<datalist>`
 *  value and dispatches standard `input` and `change` events. */
export function applyNativePopupSelectionScript(
  x: number,
  y: number,
  choice: { kind: 'select'; index: number } | { kind: 'datalist'; value: string }
): string {
  const cx = Number.isFinite(x) ? x : -1;
  const cy = Number.isFinite(y) ? y : -1;
  return `(() => {
    const el = document.elementFromPoint(${cx}, ${cy});
    if (!el) return false;
    const choice = ${JSON.stringify(choice)};
    if (choice.kind === 'select') {
      const select = el.closest ? el.closest('select') : null;
      if (!(select instanceof HTMLSelectElement) || select.disabled) return false;
      if (choice.index < 0 || choice.index >= select.options.length) return false;
      if (select.selectedIndex !== choice.index) {
        select.selectedIndex = choice.index;
        select.dispatchEvent(new Event('input', { bubbles: true }));
        select.dispatchEvent(new Event('change', { bubbles: true }));
      }
      return true;
    }
    const input = el.closest ? el.closest('input[list]') : null;
    if (!(input instanceof HTMLInputElement) || input.disabled || input.readOnly) return false;
    const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')?.set;
    if (setter) setter.call(input, choice.value);
    else input.value = choice.value;
    input.dispatchEvent(new Event('input', { bubbles: true }));
    input.dispatchEvent(new Event('change', { bubbles: true }));
    return true;
  })()`;
}

/** Builds an Electron Menu template from a probed `<select>` or `<datalist>`.
 *  Groups `<optgroup>` options under disabled headers with separators. */
export function buildNativePopupMenuTemplate(
  control: NativePopupControl,
  onSelect: (option: NativePopupOption) => void
): MenuItemConstructorOptions[] {
  const items: MenuItemConstructorOptions[] = [];
  let lastGroup: string | undefined;
  for (const option of control.options) {
    if (option.group && option.group !== lastGroup) {
      if (items.length > 0) items.push({ type: 'separator' });
      items.push({ label: option.group, enabled: false });
      lastGroup = option.group;
    } else if (!option.group && lastGroup !== undefined) {
      items.push({ type: 'separator' });
      lastGroup = undefined;
    }
    items.push({
      label: option.label || option.value || ' ',
      type: control.kind === 'select' ? 'radio' : 'normal',
      checked: control.kind === 'select' ? option.selected : undefined,
      enabled: !option.disabled,
      click: () => onSelect(option),
    });
  }
  return items;
}

/** Inspects `(x, y)` in `guest` and, if it hits a `<select>` or `<input list>`
 *  datalist, renders an Electron app menu and applies the selected item.
 *  Returns `true` if a popup control was handled. */
export async function handleNativeSelectOrDatalistPopup(
  guest: WebContents,
  x: number,
  y: number,
  options: {
    window?: BrowserWindow;
    onApplied?: () => void;
    buildMenu?: (template: MenuItemConstructorOptions[]) => { popup(opts?: { window?: BrowserWindow }): void };
  } = {}
): Promise<boolean> {
  if (guest.isDestroyed()) return false;
  const probed = (await guest
    .executeJavaScriptInIsolatedWorld(NATIVE_POPUP_WORLD, [{ code: probeNativePopupScript(x, y) }])
    .catch(() => null)) as NativePopupControl | null;
  if (!probed || !Array.isArray(probed.options) || !probed.options.length) return false;
  let buildMenu = options.buildMenu;
  if (!buildMenu) {
    const { Menu } = await import('electron');
    buildMenu = (template: MenuItemConstructorOptions[]) => Menu.buildFromTemplate(template);
  }
  const createMenu = buildMenu;
  return await new Promise<boolean>((resolve) => {
    let settled = false;
    const finish = (handled: boolean) => {
      if (settled) return;
      settled = true;
      resolve(handled);
    };
    const template = buildNativePopupMenuTemplate(probed, (option) => {
      if (guest.isDestroyed()) {
        finish(true);
        return;
      }
      const choice =
        probed.kind === 'select'
          ? ({ kind: 'select', index: option.index } as const)
          : ({ kind: 'datalist', value: option.value } as const);
      void guest
        .executeJavaScriptInIsolatedWorld(NATIVE_POPUP_WORLD, [{ code: applyNativePopupSelectionScript(x, y, choice) }])
        .then((applied) => {
          if (applied) options.onApplied?.();
        })
        .catch(() => undefined)
        .finally(() => finish(true));
    });
    const menu = createMenu(template);
    try {
      menu.popup({
        ...(options.window && !options.window.isDestroyed() ? { window: options.window } : {}),
        callback: () => finish(true),
      } as { window?: BrowserWindow });
    } catch {
      finish(false);
    }
  });
}
