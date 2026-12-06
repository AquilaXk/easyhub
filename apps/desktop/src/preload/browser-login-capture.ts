/** Captures sign-in form submissions inside the built-in browser partition's
 *  isolated preload context and notifies the main process directly. Never
 *  exposes globals to page JavaScript and never logs or persists credentials. */

// COUPLING: apps/desktop/src/main/browser/password-save-prompt.ts listens on this exact channel.
export const BROWSER_PAGE_LOGIN_CHANNEL = 'easyhub-browser-page-login';

// WHY: bound captured login field lengths before crossing guest IPC.
export const MAX_LOGIN_USERNAME_CHARS = 512;
// WHY: bound captured login passwords before crossing guest IPC.
export const MAX_LOGIN_PASSWORD_CHARS = 4096;
// WHY: bound DOM walk on large documents so capture never stalls page input.
const MAX_WALKED_ELEMENTS = 4096;
// WHY: wait briefly after an SPA submit to see whether the login form closed without navigating.
const SPA_SETTLE_DELAY_MS = 900;
// WHY: coalesce click-on-submit-button + form submit events for the same gesture.
const SUBMIT_DEDUPE_MS = 250;
// WHY: reject control characters that cannot belong to a valid login identifier.
const CONTROL_CHAR_RE = /[\u0000-\u001f\u007f]/;

export type BrowserPageLoginSignal =
  | { kind: 'username'; username: string }
  | { kind: 'submit'; username: string; password: string }
  | { kind: 'settled' };

function autocompleteTokens(element: HTMLInputElement): string[] {
  return String(element.autocomplete || element.getAttribute('autocomplete') || '')
    .toLowerCase()
    .split(/\s+/)
    .filter(Boolean);
}

function inputType(element: HTMLInputElement): string {
  return String(element.type || 'text').toLowerCase();
}

function isHiddenByStyle(element: HTMLElement): boolean {
  if (element.getAttribute('aria-hidden') === 'true' || element.hidden) return true;
  const view = element.ownerDocument?.defaultView;
  if (!view || typeof view.getComputedStyle !== 'function') return false;
  const style = view.getComputedStyle(element);
  if (style.display === 'none' || style.visibility === 'hidden') return true;
  if (style.opacity !== '' && Number(style.opacity) === 0) return true;
  // In real Chromium, a rendered document has non-zero root layout; in jsdom rects are always 0x0.
  const rootRect = element.ownerDocument.documentElement?.getBoundingClientRect?.();
  if (rootRect && (rootRect.width > 0 || rootRect.height > 0)) {
    const rect = element.getBoundingClientRect();
    if (rect.width <= 0 || rect.height <= 0) return true;
  }
  return false;
}

function isVisibleInput(element: HTMLInputElement): boolean {
  if (!element.isConnected || element.disabled) return false;
  if (inputType(element) === 'hidden') return false;
  return !isHiddenByStyle(element);
}

function collectInputs(root: Document | Element): HTMLInputElement[] {
  const inputs: HTMLInputElement[] = [];
  let visited = 0;
  const visit = (node: ParentNode): void => {
    const elements = node.querySelectorAll('*');
    for (let i = 0; i < elements.length && visited < MAX_WALKED_ELEMENTS; i++) {
      visited += 1;
      const el = elements[i];
      if (el.tagName === 'INPUT') inputs.push(el as HTMLInputElement);
      const shadow = (el as Element & { shadowRoot?: ShadowRoot | null }).shadowRoot;
      if (shadow) visit(shadow);
    }
  };
  visit(root);
  return inputs;
}

function cleanUsername(raw: string): string {
  const trimmed = raw.trim();
  if (!trimmed || trimmed.length > MAX_LOGIN_USERNAME_CHARS || CONTROL_CHAR_RE.test(trimmed)) return '';
  return trimmed;
}

function cleanPassword(raw: string): string {
  if (!raw || raw.length > MAX_LOGIN_PASSWORD_CHARS) return '';
  return raw;
}

function selectPassword(inputs: readonly HTMLInputElement[]): { element: HTMLInputElement; password: string } | null {
  const candidates = inputs.filter((element) => {
    if (!isVisibleInput(element) || inputType(element) !== 'password') return false;
    if (autocompleteTokens(element).includes('one-time-code')) return false;
    return cleanPassword(element.value).length > 0;
  });
  if (candidates.length === 0) return null;
  if (candidates.length === 1) {
    return { element: candidates[0], password: cleanPassword(candidates[0].value) };
  }
  // Multiple non-empty password fields: accept when all match (e.g. new-password + confirm)
  // or when two new-password fields match alongside a current-password field.
  const newPasswordFields = candidates.filter((el) => autocompleteTokens(el).includes('new-password'));
  if (newPasswordFields.length >= 2) {
    const first = cleanPassword(newPasswordFields[0].value);
    if (first && newPasswordFields.every((el) => el.value === first)) {
      return { element: newPasswordFields[0], password: first };
    }
    return null;
  }
  const first = cleanPassword(candidates[0].value);
  if (first && candidates.every((el) => el.value === first)) {
    return { element: candidates[0], password: first };
  }
  return null;
}

function scoreUsernameField(
  element: HTMLInputElement,
  passwordElement: HTMLInputElement | null,
  visible: boolean = isVisibleInput(element)
): number {
  const type = inputType(element);
  const tokens = autocompleteTokens(element);
  if (!visible) {
    // Allow a hidden username field only as an active step-2 carrier alongside a password field.
    if (!passwordElement || type !== 'hidden' || element.disabled || !element.isConnected) return -1;
    const identity = `${element.name || ''} ${element.id || ''}`;
    if (!tokens.includes('username') && !tokens.includes('email') && !/(?:user|email|login|account)/i.test(identity)) {
      return -1;
    }
  } else if (!['text', 'email', 'tel', 'url'].includes(type)) {
    return -1;
  }
  if (tokens.includes('one-time-code') || tokens.includes('cc-number')) return -1;
  const identity = [
    element.name,
    element.id,
    element.placeholder,
    element.getAttribute('aria-label'),
  ]
    .map((part) => String(part || ''))
    .join(' ');
  let score = visible ? 30 : 0;
  if (tokens.includes('username')) score += 120;
  if (tokens.includes('email')) score += 100;
  if (type === 'email') score += 60;
  if (/(?:user|email|login|identifier|account|id\b)/i.test(identity)) score += 50;
  if (passwordElement && element.compareDocumentPosition(passwordElement) & 4) score += 15;
  return score;
}

// WHY: step-1 capture without a password field requires positive username/email metadata (not any generic text box).
const MIN_STEP1_USERNAME_SCORE = 50;

function selectUsername(
  inputs: readonly HTMLInputElement[],
  passwordElement: HTMLInputElement | null,
  minScore = 0
): string {
  let bestVisible: { value: string; score: number } | null = null;
  let bestHidden: { value: string; score: number } | null = null;
  for (const element of inputs) {
    const value = cleanUsername(element.value);
    if (!value) continue;
    const visible = isVisibleInput(element);
    const score = scoreUsernameField(element, passwordElement, visible);
    if (score < minScore) continue;
    if (visible) {
      if (!bestVisible || score > bestVisible.score) bestVisible = { value, score };
    } else if (!bestHidden || score > bestHidden.score) {
      bestHidden = { value, score };
    }
  }
  return bestVisible?.value ?? bestHidden?.value ?? '';
}

// WHY: exclude obvious non-submit controls (modal close, cancel, show-password toggles, forgot-password) from capture.
const NON_SUBMIT_CONTROL_RE =
  /(?:^|[\s_-])(?:cancel|close|dismiss|back|show|hide|reveal|toggle|clear|forgot|help|reset|cookie|privacy|reject|decline|skip|visibility|eye)(?:$|[\s_-])/i;
const CLOSE_GLYPH_RE = /^[×✕✖✗x←]$/i;

function isElementNode(target: EventTarget | null): target is Element {
  return Boolean(target && typeof target === 'object' && (target as { nodeType?: unknown }).nodeType === 1);
}

function isExplicitSubmitControl(control: Element): boolean {
  if (control.tagName === 'INPUT') {
    return String((control as HTMLInputElement).type || '').toLowerCase() === 'submit';
  }
  if (control.tagName === 'BUTTON') {
    const rawType = (control.getAttribute('type') || '').trim().toLowerCase();
    if (rawType === 'submit') return true;
    return rawType === '' && Boolean((control as HTMLButtonElement).form ?? control.closest('form'));
  }
  return false;
}

function isAuxiliaryControl(control: Element): boolean {
  if (control.tagName === 'BUTTON' && String((control as HTMLButtonElement).type || '').toLowerCase() === 'reset') {
    return true;
  }
  if (control.hasAttribute('aria-pressed') || control.hasAttribute('aria-expanded')) return true;
  if (CLOSE_GLYPH_RE.test(String(control.textContent || '').trim())) return true;
  if (isExplicitSubmitControl(control)) return false;
  const label = [
    control.getAttribute('aria-label'),
    control.getAttribute('title'),
    control.textContent,
    control.getAttribute('name'),
    control.id,
  ]
    .map((part) => String(part || '').trim())
    .filter(Boolean)
    .join(' ');
  return NON_SUBMIT_CONTROL_RE.test(label);
}

function formHasExplicitSubmit(form: Element): boolean {
  const buttons = form.querySelectorAll('button, input[type="submit"]');
  for (let i = 0; i < buttons.length; i++) {
    const el = buttons[i];
    if (isExplicitSubmitControl(el) && !(el as HTMLButtonElement).disabled) return true;
  }
  return false;
}

const CLICKABLE_CONTROL_SELECTOR = 'button, input[type="submit"], input[type="button"], [role="button"]';

function closestControl(target: EventTarget | null): Element | null {
  if (!isElementNode(target) || typeof target.closest !== 'function') return null;
  return target.closest(CLICKABLE_CONTROL_SELECTOR);
}

function findSpaScope(control: Element, doc: Document): Element | null {
  // Never treat a click in a navigation/header/footer landmark as submitting an unrelated login form.
  const landmark = control.closest('nav, header, footer, [role="navigation"], [role="banner"]');
  let node: Element | null = control.parentElement;
  while (node && node !== doc.documentElement) {
    if (landmark && node === landmark.parentElement) return null;
    if (node.querySelector('input')) return node;
    node = node.parentElement;
  }
  return null;
}

export interface BrowserLoginCaptureOptions {
  document: Document;
  window: Window;
  send(signal: BrowserPageLoginSignal): void;
  now?: () => number;
  settleDelayMs?: number;
  dedupeWindowMs?: number;
}

/** Installs passive capture-phase listeners to detect sign-in submissions. */
export function installBrowserLoginCapture(options: BrowserLoginCaptureOptions): () => void {
  const { document, window, send } = options;
  const now = options.now ?? (() => Date.now());
  const settleDelayMs = options.settleDelayMs ?? SPA_SETTLE_DELAY_MS;
  const dedupeWindowMs = options.dedupeWindowMs ?? SUBMIT_DEDUPE_MS;
  let lastSubmit: { username: string; password: string; at: number } | null = null;
  let lastSubmitTimer: ReturnType<typeof setTimeout> | null = null;
  let settleTimer: ReturnType<typeof setTimeout> | null = null;
  let watchedPassword: HTMLInputElement | null = null;

  const clearLastSubmit = (): void => {
    if (lastSubmitTimer !== null) {
      clearTimeout(lastSubmitTimer);
      lastSubmitTimer = null;
    }
    lastSubmit = null;
  };

  const clearSettle = (): void => {
    if (settleTimer !== null) {
      clearTimeout(settleTimer);
      settleTimer = null;
    }
    watchedPassword = null;
  };

  const scheduleSettle = (passwordElement: HTMLInputElement): void => {
    clearSettle();
    watchedPassword = passwordElement;
    settleTimer = setTimeout(() => {
      const target = watchedPassword;
      settleTimer = null;
      watchedPassword = null;
      if (!target) return;
      if (!target.isConnected || !isVisibleInput(target)) {
        send({ kind: 'settled' });
      }
    }, settleDelayMs);
  };

  const inspect = (scopeRoot: Document | Element | null, strictScope: boolean): void => {
    const scopedInputs = scopeRoot ? collectInputs(scopeRoot) : [];
    const docInputs = strictScope || scopeRoot === document ? scopedInputs : collectInputs(document);
    const pickedPassword = selectPassword(scopedInputs) ?? (strictScope ? null : selectPassword(docInputs));
    if (pickedPassword) {
      const formInputs = pickedPassword.element.form ? collectInputs(pickedPassword.element.form) : scopedInputs;
      const username =
        selectUsername(formInputs, pickedPassword.element) ||
        (strictScope ? '' : selectUsername(docInputs, pickedPassword.element));
      const timestamp = now();
      if (lastSubmit && timestamp - lastSubmit.at > dedupeWindowMs) {
        clearLastSubmit();
      }
      if (
        lastSubmit &&
        lastSubmit.username === username &&
        lastSubmit.password === pickedPassword.password &&
        timestamp - lastSubmit.at <= dedupeWindowMs
      ) {
        return;
      }
      clearLastSubmit();
      if (dedupeWindowMs > 0) {
        lastSubmit = { username, password: pickedPassword.password, at: timestamp };
        lastSubmitTimer = setTimeout(() => {
          lastSubmitTimer = null;
          lastSubmit = null;
        }, dedupeWindowMs);
      }
      send({ kind: 'submit', username, password: pickedPassword.password });
      scheduleSettle(pickedPassword.element);
      return;
    }
    // Step 1 of a two-step login: remember the entered username/email when no password field is shown yet.
    const username = selectUsername(
      scopedInputs.length ? scopedInputs : strictScope ? [] : docInputs,
      null,
      MIN_STEP1_USERNAME_SCORE
    );
    if (username) send({ kind: 'username', username });
  };

  const onSubmit = (event: Event): void => {
    const form = isElementNode(event.target) ? event.target : null;
    inspect(form ?? document, Boolean(form));
  };

  const onKeyDown = (event: KeyboardEvent): void => {
    if (event.key !== 'Enter' || event.isComposing) return;
    const target = event.target;
    if (!isElementNode(target) || target.tagName !== 'INPUT') return;
    const input = target as HTMLInputElement;
    if (input.form) {
      inspect(input.form, true);
      return;
    }
    const isPassword = inputType(input) === 'password' && !autocompleteTokens(input).includes('one-time-code');
    const isUsername = scoreUsernameField(input, null) >= MIN_STEP1_USERNAME_SCORE;
    if (!isPassword && !isUsername) return;
    const spaScope = findSpaScope(input, document);
    inspect(spaScope ?? document, Boolean(spaScope));
  };

  const onClick = (event: Event): void => {
    const control = closestControl(event.target);
    if (!control) return;
    if (isAuxiliaryControl(control)) {
      clearSettle();
      return;
    }
    const form = (control as HTMLButtonElement).form ?? control.closest('form');
    if (form && !isExplicitSubmitControl(control) && formHasExplicitSubmit(form)) {
      return;
    }
    if (form) {
      inspect(form, true);
      return;
    }
    const spaScope = findSpaScope(control, document);
    if (spaScope) inspect(spaScope, true);
  };

  const onPageHide = (): void => {
    clearSettle();
    clearLastSubmit();
  };

  document.addEventListener('submit', onSubmit, true);
  document.addEventListener('keydown', onKeyDown, true);
  document.addEventListener('click', onClick, true);
  window.addEventListener('pagehide', onPageHide, true);

  return () => {
    clearSettle();
    clearLastSubmit();
    document.removeEventListener('submit', onSubmit, true);
    document.removeEventListener('keydown', onKeyDown, true);
    document.removeEventListener('click', onClick, true);
    window.removeEventListener('pagehide', onPageHide, true);
  };
}
