/** Main-process owner of built-in browser "Save password?" / "Update password?"
 *  prompts. Captured passwords remain strictly in main-process memory until the
 *  user accepts (sealing into CredentialVault) or declines (discarded at once);
 *  passwords never cross IPC back to the desktop shell renderer. */
import type { IpcMain, IpcMainEvent, Session, WebContents, WebFrameMain } from 'electron';

import {
  BROWSER_PAGE_LOGIN_CHANNEL,
  MAX_LOGIN_PASSWORD_CHARS,
  MAX_LOGIN_USERNAME_CHARS,
  type BrowserPageLoginSignal,
} from '../../preload/browser-login-capture';
import type { CredentialVault } from './credential-vault';
import { registrableHost } from './linked-sign-in';
import { secureOrigin } from './secure-origin';

// WHY: drop staged sign-in candidates if no navigation or SPA settle completes within a minute.
const STAGED_SUBMISSION_TTL_MS = 60_000;
// WHY: retain step-1 usernames briefly for two-step sign-in flows on the same origin.
const STEP1_USERNAME_TTL_MS = 5 * 60_000;
// WHY: cap the in-memory "never save for this site" set so memory stays bounded.
const MAX_NEVER_ORIGINS = 500;
// WHY: reject control characters that cannot belong to a valid login identifier.
const CONTROL_CHAR_RE = /[\u0000-\u001f\u007f]/;
// WHY: Chromium net::ERR_ABORTED (-3) fires normally when a redirect cancels an earlier navigation.
const CHROMIUM_ERR_ABORTED = -3;
// WHY: reject obvious failed-login redirects back to the same path with an error query parameter.
const ERROR_QUERY_KEY_RE = /^(?:error|err|failed|fail|invalid|denied|login_error|auth_error|error_code)$/i;

function sameSite(originA: string, originB: string): boolean {
  if (originA === originB) return true;
  try {
    const hostA = registrableHost(new URL(originA).hostname);
    const hostB = registrableHost(new URL(originB).hostname);
    return Boolean(hostA) && hostA === hostB;
  } catch {
    return false;
  }
}

function isErrorReturnUrl(fromUrl: string, toUrl: string): boolean {
  try {
    const from = new URL(fromUrl);
    const to = new URL(toUrl);
    if (from.origin !== to.origin || from.pathname !== to.pathname) return false;
    for (const [key, value] of to.searchParams) {
      if (ERROR_QUERY_KEY_RE.test(key) && value !== '0' && value.toLowerCase() !== 'false') return true;
    }
    return false;
  } catch {
    return false;
  }
}

/** What the renderer sees for a pending save-password prompt: never the password. */
export interface BrowserPasswordSavePrompt {
  id: string;
  origin: string;
  username: string;
  update: boolean;
}

export type BrowserPasswordSaveVault = Pick<CredentialVault, 'isWritable' | 'matchLogin' | 'upsert'>;

export type PasswordSaveGuest = Pick<WebContents, 'on' | 'once' | 'getURL' | 'isDestroyed'> & {
  mainFrame?: Pick<WebFrameMain, 'url'> | null;
};

interface StagedSubmission {
  origin: string;
  username: string;
  password: string;
  fromUrl: string;
  submittedAt: number;
}

interface RememberedUsername {
  origin: string;
  username: string;
  seenAt: number;
}

interface PendingSaveEntry extends BrowserPasswordSavePrompt {
  password: string;
  landedOrigin: string;
}

interface InFlightPromotion {
  origin: string;
  landedOrigin: string;
  fromUrl: string;
  gen: number;
}

function isAllowedPromptOrigin(destOrigin: string, origin: string, landedOrigin: string): boolean {
  return Boolean(destOrigin) && (destOrigin === origin || destOrigin === landedOrigin);
}

/** Fail-closed validation of a guest preload login signal. */
export function parseBrowserLoginSignal(raw: unknown): BrowserPageLoginSignal | null {
  if (!raw || typeof raw !== 'object') return null;
  const record = raw as Record<string, unknown>;
  switch (record.kind) {
    case 'settled':
      return { kind: 'settled' };
    case 'username': {
      if (typeof record.username !== 'string') return null;
      const username = record.username.trim();
      if (!username || username.length > MAX_LOGIN_USERNAME_CHARS || CONTROL_CHAR_RE.test(username)) return null;
      return { kind: 'username', username };
    }
    case 'submit': {
      if (typeof record.username !== 'string' || typeof record.password !== 'string') return null;
      const username = record.username.trim();
      if (username.length > MAX_LOGIN_USERNAME_CHARS || CONTROL_CHAR_RE.test(username)) return null;
      const password = record.password;
      if (!password || password.length > MAX_LOGIN_PASSWORD_CHARS) return null;
      return { kind: 'submit', username, password };
    }
    default:
      return null;
  }
}

export interface BrowserPasswordSaveOptions {
  vault: BrowserPasswordSaveVault;
  /** True when the agent (not a person) is currently driving this page. */
  isAgentControlled?(guest: PasswordSaveGuest): boolean;
  now?: () => number;
  onError?(error: unknown): void;
}

export function createBrowserPasswordSavePrompts(options: BrowserPasswordSaveOptions) {
  const now = options.now ?? (() => Date.now());
  const staged = new WeakMap<PasswordSaveGuest, StagedSubmission>();
  const rememberedUsernames = new WeakMap<PasswordSaveGuest, RememberedUsername>();
  const pendingMap = new WeakMap<PasswordSaveGuest, PendingSaveEntry>();
  const inFlight = new WeakMap<PasswordSaveGuest, InFlightPromotion>();
  const generations = new WeakMap<PasswordSaveGuest, number>();
  const neverOrigins = new Set<string>();
  let serial = 0;

  const bumpGeneration = (guest: PasswordSaveGuest): number => {
    const next = (generations.get(guest) ?? 0) + 1;
    generations.set(guest, next);
    return next;
  };

  const rememberNeverOrigin = (origin: string): void => {
    if (neverOrigins.has(origin)) return;
    if (neverOrigins.size >= MAX_NEVER_ORIGINS) {
      const oldest = neverOrigins.values().next().value;
      if (oldest !== undefined) neverOrigins.delete(oldest);
    }
    neverOrigins.add(origin);
  };

  const clearGuest = (guest: PasswordSaveGuest): void => {
    bumpGeneration(guest);
    staged.delete(guest);
    inFlight.delete(guest);
    rememberedUsernames.delete(guest);
    pendingMap.delete(guest);
  };

  const rememberedUsernameFor = (guest: PasswordSaveGuest, origin: string): string => {
    const entry = rememberedUsernames.get(guest);
    if (!entry) return '';
    if (entry.origin !== origin || now() - entry.seenAt > STEP1_USERNAME_TTL_MS) {
      rememberedUsernames.delete(guest);
      return '';
    }
    return entry.username;
  };

  async function promote(guest: PasswordSaveGuest, landedOrigin?: string): Promise<void> {
    const entry = staged.get(guest);
    if (!entry) return;
    staged.delete(guest);
    if (now() - entry.submittedAt > STAGED_SUBMISSION_TTL_MS) return;
    if (guest.isDestroyed() || options.isAgentControlled?.(guest)) return;
    if (neverOrigins.has(entry.origin) || !options.vault.isWritable()) return;
    const targetLandedOrigin = landedOrigin ? secureOrigin(landedOrigin) : entry.origin;
    if (!targetLandedOrigin || !sameSite(entry.origin, targetLandedOrigin)) return;
    const gen = bumpGeneration(guest);
    inFlight.set(guest, {
      origin: entry.origin,
      landedOrigin: targetLandedOrigin,
      fromUrl: entry.fromUrl,
      gen,
    });
    let match: 'same' | 'different' | 'missing';
    try {
      match = await options.vault.matchLogin(entry.origin, entry.username, entry.password);
    } catch (error) {
      options.onError?.(error);
      return;
    } finally {
      if (inFlight.get(guest)?.gen === gen) inFlight.delete(guest);
    }
    if (generations.get(guest) !== gen || guest.isDestroyed()) return;
    if (neverOrigins.has(entry.origin) || options.isAgentControlled?.(guest)) return;
    const currentOrigin = secureOrigin(guest.getURL());
    if (!isAllowedPromptOrigin(currentOrigin, entry.origin, targetLandedOrigin)) return;
    if (match === 'same') return;
    pendingMap.set(guest, {
      id: `save_password_${++serial}`,
      origin: entry.origin,
      username: entry.username,
      password: entry.password,
      update: match === 'different',
      landedOrigin: targetLandedOrigin,
    });
  }

  /** Accepts one main-frame login capture signal from the browser partition preload. */
  function capture(
    guest: PasswordSaveGuest,
    senderFrame: Pick<WebFrameMain, 'url'> | null | undefined,
    rawPayload: unknown
  ): void {
    if (guest.isDestroyed() || options.isAgentControlled?.(guest)) return;
    // Strictly require main-frame origin; cross-origin subframes or empty frame URLs cannot spoof the page's site.
    if (!senderFrame || !guest.mainFrame || senderFrame !== guest.mainFrame) return;
    const frameUrl = typeof senderFrame.url === 'string' ? senderFrame.url : '';
    const origin = secureOrigin(frameUrl);
    if (!origin || neverOrigins.has(origin) || !options.vault.isWritable()) return;
    const signal = parseBrowserLoginSignal(rawPayload);
    if (!signal) return;
    switch (signal.kind) {
      case 'username':
        rememberedUsernames.set(guest, { origin, username: signal.username, seenAt: now() });
        return;
      case 'submit': {
        const username = signal.username || rememberedUsernameFor(guest, origin);
        if (!username) return;
        rememberedUsernames.delete(guest);
        pendingMap.delete(guest);
        inFlight.delete(guest);
        bumpGeneration(guest);
        staged.set(guest, {
          origin,
          username,
          password: signal.password,
          fromUrl: frameUrl,
          submittedAt: now(),
        });
        return;
      }
      case 'settled': {
        const candidate = staged.get(guest);
        if (!candidate || candidate.origin !== origin) return;
        void promote(guest);
        return;
      }
      default: {
        const exhaustive: never = signal;
        return exhaustive;
      }
    }
  }

  /** Watches one browser guest's navigations and teardown to promote or drop candidates. */
  function watch(guest: PasswordSaveGuest): void {
    guest.on('did-navigate', (_event: unknown, url: string, httpResponseCode: number) => {
      const destOrigin = secureOrigin(url);
      const active = pendingMap.get(guest);
      if (active && !isAllowedPromptOrigin(destOrigin, active.origin, active.landedOrigin)) {
        pendingMap.delete(guest);
      }
      const activePromotion = inFlight.get(guest);
      if (
        activePromotion &&
        ((typeof httpResponseCode === 'number' && httpResponseCode >= 400) ||
          !isAllowedPromptOrigin(destOrigin, activePromotion.origin, activePromotion.landedOrigin) ||
          !sameSite(activePromotion.origin, destOrigin) ||
          isErrorReturnUrl(activePromotion.fromUrl, url))
      ) {
        inFlight.delete(guest);
        bumpGeneration(guest);
      }
      const candidate = staged.get(guest);
      if (!candidate) return;
      if (
        (typeof httpResponseCode === 'number' && httpResponseCode >= 400) ||
        !destOrigin ||
        !sameSite(candidate.origin, destOrigin) ||
        isErrorReturnUrl(candidate.fromUrl, url)
      ) {
        staged.delete(guest);
        return;
      }
      void promote(guest, destOrigin);
    });
    guest.on('did-navigate-in-page', (_event: unknown, url: string, isMainFrame: boolean) => {
      if (!isMainFrame) return;
      const destOrigin = secureOrigin(url);
      const active = pendingMap.get(guest);
      if (active && !isAllowedPromptOrigin(destOrigin, active.origin, active.landedOrigin)) {
        pendingMap.delete(guest);
      }
      const activePromotion = inFlight.get(guest);
      if (
        activePromotion &&
        (!isAllowedPromptOrigin(destOrigin, activePromotion.origin, activePromotion.landedOrigin) ||
          !sameSite(activePromotion.origin, destOrigin) ||
          isErrorReturnUrl(activePromotion.fromUrl, url))
      ) {
        inFlight.delete(guest);
        bumpGeneration(guest);
      }
      const candidate = staged.get(guest);
      if (!candidate || url === candidate.fromUrl) return;
      if (!destOrigin || !sameSite(candidate.origin, destOrigin) || isErrorReturnUrl(candidate.fromUrl, url)) {
        staged.delete(guest);
        return;
      }
      void promote(guest, destOrigin);
    });
    guest.on(
      'did-fail-load',
      (_event: unknown, errorCode: number, _errorDescription: string, _validatedURL: string, isMainFrame: boolean) => {
        if (isMainFrame && errorCode !== CHROMIUM_ERR_ABORTED) {
          staged.delete(guest);
          if (inFlight.delete(guest)) bumpGeneration(guest);
        }
      }
    );
    guest.once('destroyed', () => clearGuest(guest));
  }

  /** The currently offered save-password prompt for `guest`, without its secret. */
  function pending(guest: PasswordSaveGuest): BrowserPasswordSavePrompt | undefined {
    const entry = pendingMap.get(guest);
    if (!entry) return undefined;
    return {
      id: entry.id,
      origin: entry.origin,
      username: entry.username,
      update: entry.update,
    };
  }

  /** Resolves the pending save-password prompt for `guest`. Returns false if stale. */
  async function answer(
    guest: PasswordSaveGuest,
    requestId: string,
    accept: boolean,
    remember?: 'site' | 'all'
  ): Promise<boolean> {
    const entry = pendingMap.get(guest);
    if (!entry || entry.id !== requestId) return false;
    pendingMap.delete(guest);
    bumpGeneration(guest);
    if (accept) {
      await options.vault.upsert({
        origin: entry.origin,
        username: entry.username,
        password: entry.password,
        source: 'browser',
      });
    } else if (remember === 'site') {
      rememberNeverOrigin(entry.origin);
    }
    return true;
  }

  return { capture, watch, pending, answer, promote };
}

export type BrowserPasswordSavePrompts = ReturnType<typeof createBrowserPasswordSavePrompts>;

/** Receives login capture signals only from guests running inside `partition`. */
export function installBrowserPasswordSaveIpc(
  ipc: Pick<IpcMain, 'on' | 'removeListener'>,
  partition: Session,
  onCapture: (guest: WebContents, senderFrame: WebFrameMain | null, payload: unknown) => void
): () => void {
  const listener = (event: IpcMainEvent, payload: unknown) => {
    if (event.sender.isDestroyed() || event.sender.session !== partition) return;
    onCapture(event.sender, event.senderFrame, payload);
  };
  ipc.on(BROWSER_PAGE_LOGIN_CHANNEL, listener);
  return () => {
    ipc.removeListener(BROWSER_PAGE_LOGIN_CHANNEL, listener);
  };
}
