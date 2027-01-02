// Browser E2E verification and screenshot capture over Chrome DevTools Protocol
// using Node 24 built-in WebSocket (no Playwright dependency required).
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

const CHROME_PATH = process.env.CHROME_PATH ?? '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome';
const BASE_URL = process.env.DOCS_URL ?? 'http://127.0.0.1:4330/easyhub/';
const SHOT_DIR = process.env.SHOT_DIR ?? '';
const CDP_PORT = Number(process.env.CDP_PORT ?? '9229');
const STARTUP_TIMEOUT_MS = 45_000;
const CDP_TIMEOUT_MS = 20_000;
const DIAGNOSTIC_TIMEOUT_MS = 1_500;
const FONT_POLL_INTERVAL_MS = 50;
const SHUTDOWN_GRACE_MS = 3_000;
const CHROME_STDERR_LIMIT = 8_192;
const PROFILE_DIR = mkdtempSync(join(tmpdir(), 'easyhub-docs-chrome-'));

if (SHOT_DIR) mkdirSync(SHOT_DIR, { recursive: true });

const pause = (ms) => new Promise((r) => setTimeout(r, ms));

let chromeExit;
let chromeStderr = '';
const pendingRequests = new Map();

function chromeExitText() {
  if (chromeExit?.error) return `Chrome failed to launch: ${chromeExit.error.message}`;
  if (chromeExit?.signal) return `Chrome exited with signal ${chromeExit.signal}`;
  return `Chrome exited with code ${chromeExit?.code ?? 'unknown'}`;
}

function chromeStderrHint() {
  const text = chromeStderr.trim();
  return text ? `\nChrome stderr:\n${text}` : '';
}

class CdpClient {
  constructor(wsUrl) {
    this.ws = new WebSocket(wsUrl);
    this.seq = 0;
    this.pending = new Map();
    this.listeners = new Map();
    this.closed = false;
    this.crashed = null;
    this.ready = new Promise((resolve, reject) => {
      const timer = setTimeout(
        () => reject(new Error(`CDP WebSocket did not open within ${CDP_TIMEOUT_MS}ms`)),
        CDP_TIMEOUT_MS
      );
      this.ws.addEventListener(
        'open',
        () => {
          clearTimeout(timer);
          resolve();
        },
        { once: true }
      );
      this.ws.addEventListener(
        'error',
        (err) => {
          clearTimeout(timer);
          reject(err instanceof Error ? err : new Error('CDP WebSocket error'));
        },
        { once: true }
      );
    });
    this.ready.catch(() => {});
    this.ws.addEventListener('close', () => {
      this.closed = true;
      this.rejectPending(new Error('CDP WebSocket closed'));
    });
    this.ws.addEventListener('message', (event) => {
      const msg = JSON.parse(String(event.data));
      if (msg.id && this.pending.has(msg.id)) {
        const { resolve, reject, timer } = this.pending.get(msg.id);
        clearTimeout(timer);
        this.pending.delete(msg.id);
        if (msg.error) reject(new Error(`${msg.error.code}: ${msg.error.message}`));
        else resolve(msg.result);
      } else if (msg.method) {
        if (msg.method === 'Inspector.targetCrashed') {
          this.crashed = new Error('CDP target crashed');
          this.rejectPending(this.crashed);
        }
        if (this.listeners.has(msg.method)) {
          for (const fn of this.listeners.get(msg.method)) fn(msg.params);
        }
      }
    });
  }

  rejectPending(error) {
    for (const entry of this.pending.values()) {
      clearTimeout(entry.timer);
      entry.reject(error);
    }
    this.pending.clear();
  }

  on(method, fn) {
    if (!this.listeners.has(method)) this.listeners.set(method, new Set());
    this.listeners.get(method).add(fn);
    return () => this.listeners.get(method)?.delete(fn);
  }

  async send(method, params = {}, timeoutMs = CDP_TIMEOUT_MS) {
    await this.ready;
    if (this.closed) throw new Error(`CDP socket closed before ${method}`);
    if (this.crashed) throw this.crashed;
    const id = ++this.seq;
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => {
        this.pending.delete(id);
        reject(new Error(`CDP ${method} timed out after ${timeoutMs}ms`));
      }, timeoutMs);
      this.pending.set(id, { resolve, reject, timer });
      try {
        this.ws.send(JSON.stringify({ id, method, params }));
      } catch (error) {
        clearTimeout(timer);
        this.pending.delete(id);
        reject(error);
      }
    });
  }

  async describePage() {
    const details = [];
    if (this.crashed) details.push('target crashed');
    if (pendingRequests.size > 0) {
      const urls = [...pendingRequests.values()].slice(0, 5);
      details.push(`pending requests: ${urls.join(', ')}${pendingRequests.size > urls.length ? ' ...' : ''}`);
    }
    try {
      const state = await this.send(
        'Runtime.evaluate',
        {
          expression: `JSON.stringify({ readyState: document.readyState, fonts: document.fonts ? document.fonts.status : "unsupported" })`,
          returnByValue: true,
        },
        DIAGNOSTIC_TIMEOUT_MS
      );
      details.push(`page state: ${state.result?.value ?? 'unknown'}`);
    } catch (error) {
      details.push(`page state unavailable: ${error instanceof Error ? error.message : String(error)}`);
    }
    const stderr = chromeStderr.trim();
    if (stderr) details.push(`chrome stderr: ${stderr.slice(-1000)}`);
    return details.join('; ');
  }

  async evaluate(expression, timeoutMs = CDP_TIMEOUT_MS) {
    let res;
    try {
      res = await this.send(
        'Runtime.evaluate',
        {
          expression,
          awaitPromise: true,
          returnByValue: true,
        },
        timeoutMs
      );
    } catch (error) {
      const message = error instanceof Error ? error.message : String(error);
      const details = await this.describePage().catch(() => '');
      throw new Error(`${message}${details ? ` (${details})` : ''}`);
    }
    if (res.exceptionDetails) {
      throw new Error(`Page exception: ${res.exceptionDetails.text} ${JSON.stringify(res.exceptionDetails.exception)}`);
    }
    return res.result?.value;
  }

  async close() {
    this.closed = true;
    try {
      this.ws.close();
    } catch {
      // already closed
    }
  }
}

async function waitForJson(url, timeoutMs = STARTUP_TIMEOUT_MS) {
  const deadline = Date.now() + timeoutMs;
  for (;;) {
    if (chromeExit) {
      throw new Error(`${chromeExitText()} before its CDP endpoint was ready${chromeStderrHint()}`);
    }
    const remaining = deadline - Date.now();
    if (remaining <= 0) {
      throw new Error(`Timed out after ${timeoutMs}ms waiting for ${url}${chromeStderrHint()}`);
    }
    try {
      const res = await fetch(url, { signal: AbortSignal.timeout(Math.min(1000, remaining)) });
      if (res.ok) return await res.json();
    } catch {
      // retry until Chrome CDP endpoint is listening
    }
    await pause(Math.min(150, Math.max(0, deadline - Date.now())));
  }
}

// WCAG 2.x relative luminance & contrast ratio for rgb(...) strings.
function parseRgb(str) {
  const m = str.match(/rgba?\(\s*([\d.]+)[,\s]+([\d.]+)[,\s]+([\d.]+)/);
  assert.ok(m, `Expected rgb() color, got: ${str}`);
  return [Number(m[1]), Number(m[2]), Number(m[3])];
}
function luminance([r, g, b]) {
  const lin = (c) => {
    const s = c / 255;
    return s <= 0.03928 ? s / 12.92 : ((s + 0.055) / 1.055) ** 2.4;
  };
  return 0.2126 * lin(r) + 0.7152 * lin(g) + 0.0722 * lin(b);
}
function contrastRatio(fg, bg) {
  const l1 = luminance(parseRgb(fg));
  const l2 = luminance(parseRgb(bg));
  return (Math.max(l1, l2) + 0.05) / (Math.min(l1, l2) + 0.05);
}

const chromeArgs = [
  '--headless=new',
  `--user-data-dir=${PROFILE_DIR}`,
  `--remote-debugging-port=${CDP_PORT}`,
  '--no-first-run',
  '--no-default-browser-check',
  '--disable-background-networking',
  '--disable-dev-shm-usage',
  '--password-store=basic',
  '--use-mock-keychain',
  '--enable-unsafe-swiftshader',
];
if (process.platform === 'linux') {
  chromeArgs.push('--no-sandbox', '--disable-gpu', '--disable-features=dbus', '--remote-debugging-address=127.0.0.1');
}
chromeArgs.push('about:blank');

const chromeSpawnOptions = {
  stdio: ['ignore', 'ignore', 'pipe'],
  ...(process.platform === 'linux' ? { env: { ...process.env, DBUS_SESSION_BUS_ADDRESS: '/dev/null' } } : {}),
};
const chrome = spawn(CHROME_PATH, chromeArgs, chromeSpawnOptions);
chrome.stderr?.setEncoding('utf8');
chrome.stderr?.on('data', (chunk) => {
  chromeStderr = (chromeStderr + chunk).slice(-CHROME_STDERR_LIMIT);
});
const chromeClosed = new Promise((resolve) => {
  chrome.once('exit', (code, signal) => {
    chromeExit = { code, signal };
    resolve();
  });
  chrome.once('error', (error) => {
    chromeExit = { error };
    resolve();
  });
});

async function stopChrome() {
  if (chromeExit) return;
  chrome.kill('SIGTERM');
  const stopped = await Promise.race([chromeClosed.then(() => true), pause(SHUTDOWN_GRACE_MS).then(() => false)]);
  if (stopped) return;
  chrome.kill('SIGKILL');
  await Promise.race([chromeClosed, pause(SHUTDOWN_GRACE_MS)]);
}

let client;
try {
  const targets = await waitForJson(`http://127.0.0.1:${CDP_PORT}/json/list`);
  const pageTarget = targets.find((t) => t.type === 'page');
  assert.ok(pageTarget?.webSocketDebuggerUrl, 'Chrome CDP page target available');
  client = new CdpClient(pageTarget.webSocketDebuggerUrl);
  await client.send('Page.enable');
  await client.send('Runtime.enable');
  await client.send('Network.enable');
  await client.send('Inspector.enable');
  await client.send('Emulation.setFocusEmulationEnabled', { enabled: true });

  const exceptions = [];
  client.on('Runtime.exceptionThrown', (params) => {
    exceptions.push(params.exceptionDetails?.text ?? JSON.stringify(params));
  });
  client.on('Network.requestWillBeSent', (params) => {
    pendingRequests.set(params.requestId, `${params.type ?? 'Other'} ${params.request.url}`);
  });
  client.on('Network.loadingFinished', (params) => {
    pendingRequests.delete(params.requestId);
  });
  client.on('Network.loadingFailed', (params) => {
    pendingRequests.delete(params.requestId);
  });

  const setViewport = async (width, height, mobile = false) => {
    await client.send('Emulation.setDeviceMetricsOverride', {
      width,
      height,
      deviceScaleFactor: 2,
      mobile,
    });
  };

  const setMedia = async (colorScheme, reducedMotion = 'no-preference') => {
    await client.send('Emulation.setEmulatedMedia', {
      features: [
        { name: 'prefers-color-scheme', value: colorScheme },
        { name: 'prefers-reduced-motion', value: reducedMotion },
      ],
    });
  };

  const waitForFontsSettled = async () => {
    const deadline = Date.now() + CDP_TIMEOUT_MS;
    for (;;) {
      const remaining = deadline - Date.now();
      if (remaining <= 0) {
        throw new Error(`document fonts did not settle within ${CDP_TIMEOUT_MS}ms`);
      }
      const raw = await client.evaluate(
        `JSON.stringify({ readyState: document.readyState, fonts: document.fonts ? document.fonts.status : "unsupported" })`,
        Math.max(1, remaining)
      );
      const state = JSON.parse(raw);
      if (state.readyState === 'complete' && (state.fonts === 'loaded' || state.fonts === 'unsupported')) {
        return;
      }
      await pause(Math.min(FONT_POLL_INTERVAL_MS, Math.max(0, deadline - Date.now())));
    }
  };

  const goto = async (url, waitMs = 1100) => {
    let cancelLoadWait = () => {};
    try {
      const loaded = new Promise((resolve, reject) => {
        const offLoad = client.on('Page.loadEventFired', () => {
          cancelLoadWait();
          resolve();
        });
        const offCrash = client.on('Inspector.targetCrashed', () => {
          cancelLoadWait();
          reject(new Error('CDP target crashed during navigation'));
        });
        const timer = setTimeout(() => {
          cancelLoadWait();
          reject(new Error(`Page.loadEventFired did not fire within ${CDP_TIMEOUT_MS}ms`));
        }, CDP_TIMEOUT_MS);
        cancelLoadWait = () => {
          clearTimeout(timer);
          offLoad();
          offCrash();
        };
      });
      loaded.catch(() => {});
      const nav = await client.send('Page.navigate', { url });
      if (nav?.errorText) throw new Error(nav.errorText);
      await loaded;
      await waitForFontsSettled();
      await pause(waitMs);
    } catch (error) {
      cancelLoadWait();
      throw new Error(`navigate ${url}: ${error instanceof Error ? error.message : String(error)}`);
    }
  };

  const snap = async (filename) => {
    if (!SHOT_DIR) return;
    const { data } = await client.send('Page.captureScreenshot', { format: 'png' });
    writeFileSync(join(SHOT_DIR, filename), Buffer.from(data, 'base64'));
  };

  // 1. Desktop Dark Home (1440x900) — single h1, header fit, WebGL2 clouds, settled hero
  await setViewport(1440, 900, false);
  await setMedia('dark', 'no-preference');
  await goto(BASE_URL, 1300);

  const heroCheck = await client.evaluate(`(() => {
    const h1s = document.querySelectorAll('h1');
    const title = document.querySelector('.lp-hero-copy h1');
    const stageImg = document.querySelector('.lp-stage-in img');
    const heroBgDark = document.querySelector('.lp-field-photo .lp-field-dark');
    const heroBgLight = document.querySelector('.lp-field-photo .lp-field-light');
    const fetchedOcean = performance.getEntriesByType('resource')
      .filter((e) => /hero-ocean-/.test(e.name))
      .map((e) => e.name);
    const hero = document.querySelector('.lp-hero-field');
    const bg = document.querySelector('.lp-field-bg');
    const parallaxGaps = [];
    for (const sy of [0, 0.5, 1]) {
      for (const px of [-1, 0, 1]) {
        for (const py of [-1, 0, 1]) {
          hero.style.setProperty('--sy', String(sy));
          hero.style.setProperty('--px', String(px));
          hero.style.setProperty('--py', String(py));
          const bgR = bg.getBoundingClientRect();
          const imgR = heroBgDark.getBoundingClientRect();
          if (imgR.top - bgR.top > 0.5 || bgR.bottom - imgR.bottom > 0.5 || imgR.left - bgR.left > 0.5 || bgR.right - imgR.right > 0.5) {
            parallaxGaps.push({ sy, px, py });
          }
        }
      }
    }
    hero.style.removeProperty('--sy');
    hero.style.removeProperty('--px');
    hero.style.removeProperty('--py');
    const bar = document.querySelector('header.header > .header');
    const barRect = bar.getBoundingClientRect();
    const headerOverflows = [...bar.children]
      .filter((el) => getComputedStyle(el).display !== 'none')
      .map((el) => {
        const r = el.getBoundingClientRect();
        return { name: el.className, left: r.left - barRect.left, right: r.right - barRect.right };
      })
      .filter((item) => item.left < -1 || item.right > 1);
    const clouds = [...document.querySelectorAll('[data-cloud]')].map((h) => ({
      ready: h.hasAttribute('data-cloud-ready'),
      w: h.querySelector('canvas')?.width ?? 0,
      h: h.querySelector('canvas')?.height ?? 0,
    }));
    return {
      h1Count: h1s.length,
      h1Id: h1s[0]?.id,
      h1Opacity: Number(getComputedStyle(title).opacity),
      stageLoaded: Boolean(stageImg?.complete && stageImg?.naturalWidth > 0),
      heroBgDarkLoaded: Boolean(heroBgDark?.complete && heroBgDark?.naturalWidth > 0),
      heroBgDarkVisible: heroBgDark ? getComputedStyle(heroBgDark).display !== 'none' : false,
      heroBgDarkPriority: heroBgDark?.fetchPriority ?? '',
      heroBgLightLazy: heroBgLight?.loading ?? '',
      fetchedOcean,
      parallaxGaps,
      navSplash: document.documentElement.hasAttribute('data-nav-splash'),
      navDockedAtTop: document.documentElement.hasAttribute('data-nav-docked'),
      headerOverflows,
      docOverflowX: document.documentElement.scrollWidth - innerWidth,
      ogLocaleCount: document.querySelectorAll('meta[property="og:locale"]').length,
      clouds,
    };
  })()`);
  assert.equal(heroCheck.h1Count, 1, 'landing renders exactly one h1');
  assert.equal(heroCheck.h1Id, '_top', 'single h1 keeps #_top skip target');
  assert.equal(heroCheck.h1Opacity, 1, 'hero h1 settles to opacity 1');
  assert.equal(heroCheck.stageLoaded, true, 'hero stage desktop image loads');
  assert.equal(heroCheck.heroBgDarkLoaded, true, 'dark hero ocean backdrop loads');
  assert.equal(heroCheck.heroBgDarkVisible, true, 'dark hero ocean backdrop is visible in dark mode');
  assert.equal(heroCheck.heroBgDarkPriority, 'high', 'active dark hero ocean backdrop gets high fetchpriority');
  assert.equal(heroCheck.heroBgLightLazy, 'lazy', 'inactive light hero ocean backdrop stays lazy on dark initial load');
  assert.ok(
    heroCheck.fetchedOcean.some((u) => u.includes('hero-ocean-dark')),
    `dark hero ocean image fetched (${JSON.stringify(heroCheck.fetchedOcean)})`
  );
  assert.ok(
    !heroCheck.fetchedOcean.some((u) => u.includes('hero-ocean-light')),
    `hidden light hero ocean image not eagerly fetched in dark mode (${JSON.stringify(heroCheck.fetchedOcean)})`
  );
  assert.deepEqual(heroCheck.parallaxGaps, [], 'hero ocean photo never exposes backdrop gaps across parallax extremes');
  assert.equal(heroCheck.navSplash, true, 'landing enables splash nav mode');
  assert.equal(heroCheck.navDockedAtTop, false, 'landing nav starts undocked inside hero');
  assert.deepEqual(heroCheck.headerOverflows, [], 'no header controls escape bar at 1440px');
  assert.ok(heroCheck.docOverflowX <= 1, `no horizontal overflow at 1440px (got ${heroCheck.docOverflowX})`);
  assert.equal(heroCheck.ogLocaleCount, 1, 'exactly one og:locale meta tag on landing');
  assert.equal(heroCheck.clouds.length, 2, 'hero and closing CTA both host CloudCanvas');
  assert.ok(
    heroCheck.clouds.every((c) => c.ready && c.w > 0 && c.h > 0),
    `WebGL2 CloudCanvas mounted (${JSON.stringify(heroCheck.clouds)})`
  );
  await snap('after-home-hero-dark.png');

  // 2. Desktop dropdown keyboard navigation + Escape closes dropdown cleanly
  const dropdownKeyCheck = await client.evaluate(`(async () => {
    const btn = document.querySelector('[aria-controls="nav-drop-0"]');
    const drop = document.getElementById('nav-drop-0');
    btn.focus();
    btn.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowDown', bubbles: true, cancelable: true }));
    await new Promise((r) => setTimeout(r, 150));
    const focusedFirst = drop.querySelector('a') === document.activeElement;
    const visOpen = getComputedStyle(drop).visibility;
    document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }));
    await new Promise((r) => setTimeout(r, 350));
    return {
      focusedFirst,
      visOpen,
      expandedAfter: btn.getAttribute('aria-expanded'),
      restoredTriggerFocus: document.activeElement === btn,
      visAfter: getComputedStyle(drop).visibility,
      opacityAfter: Number(getComputedStyle(drop).opacity),
    };
  })()`);
  assert.equal(dropdownKeyCheck.focusedFirst, true, 'ArrowDown focuses first link in desktop dropdown');
  assert.equal(dropdownKeyCheck.visOpen, 'visible', 'desktop dropdown opens visibly');
  assert.equal(dropdownKeyCheck.expandedAfter, 'false', 'Escape collapses aria-expanded');
  assert.equal(dropdownKeyCheck.restoredTriggerFocus, true, 'Escape restores focus to dropdown trigger');
  assert.equal(dropdownKeyCheck.visAfter, 'hidden', 'Escape hides desktop dropdown despite trigger focus');
  assert.equal(dropdownKeyCheck.opacityAfter, 0, 'Escape fades desktop dropdown to opacity 0');
  await client.evaluate(`(document.activeElement)?.blur?.()`);

  // 3. Scroll through Download (check dashed border, Other platforms immediate reveal), Quickstart, Benchmark, Bento, Footer
  await client.evaluate(`document.querySelector('#download').scrollIntoView({ behavior: 'instant' })`);
  await pause(700);
  const downloadCheck = await client.evaluate(`(() => {
    const dl = document.querySelector('.lp-download');
    const more = document.querySelector('.lp-dl-more');
    more?.querySelector('summary')?.click();
    const otherOpacities = [...document.querySelectorAll('.lp-dl-more-grid .lp-dl-card')]
      .map((c) => Number(getComputedStyle(c).opacity));
    more?.querySelector('summary')?.click();
    return {
      docked: document.documentElement.hasAttribute('data-nav-docked'),
      borderTopStyle: getComputedStyle(dl).borderTopStyle,
      borderTopWidth: getComputedStyle(dl).borderTopWidth,
      otherOpacities,
    };
  })()`);
  assert.equal(downloadCheck.docked, true, 'header docks once hero leaves viewport');
  assert.equal(downloadCheck.borderTopStyle, 'dashed', '#download keeps dashed top border');
  assert.equal(downloadCheck.borderTopWidth, '1px', '#download keeps 1px top border');
  assert.ok(
    downloadCheck.otherOpacities.every((o) => o === 1),
    `Other platforms cards visible immediately on open (${JSON.stringify(downloadCheck.otherOpacities)})`
  );
  await snap('after-home-download-dark.png');

  await client.evaluate(`(() => {
    const q = document.querySelector('.lp-scene-quick');
    const r = q.getBoundingClientRect();
    window.scrollTo(0, r.top + window.scrollY + r.height * 0.25);
  })()`);
  await pause(700);
  const quickCheck = await client.evaluate(`(() => {
    const quick = document.querySelector('.lp-quick');
    const box = quick.getBoundingClientRect();
    const navBottom = document.querySelector('header.header > .header').getBoundingClientRect().bottom;
    const lines = [...document.querySelectorAll('.lp-kline')].map((el) => {
      const r = el.getBoundingClientRect();
      return {
        text: el.textContent,
        clippedTop: r.top < Math.max(box.top, navBottom) - 1,
        clippedBottom: r.bottom > box.bottom + 1,
        clip: getComputedStyle(el).clipPath,
      };
    });
    const pre = document.querySelector('.lp-quick .lp-terminal pre');
    return {
      position: getComputedStyle(quick).position,
      boxTop: box.top,
      navBottom,
      lines,
      termOverflowX: pre.scrollWidth - pre.clientWidth,
    };
  })()`);
  assert.equal(quickCheck.position, 'sticky', 'Quickstart scene keeps sticky positioning on desktop');
  assert.ok(
    quickCheck.boxTop >= quickCheck.navBottom - 2,
    `Quickstart card sits cleanly below docked header (boxTop=${quickCheck.boxTop.toFixed(1)}, navBottom=${quickCheck.navBottom.toFixed(1)})`
  );
  assert.ok(
    quickCheck.lines.every((l) => !l.clippedTop && !l.clippedBottom),
    `Quickstart kinetic lines stay unclipped below header (${JSON.stringify(quickCheck.lines)})`
  );
  assert.ok(
    quickCheck.termOverflowX <= 1,
    `Quickstart terminal lines fit without horizontal clipping at 1440px (overflow=${quickCheck.termOverflowX})`
  );
  await snap('after-home-quick-dark.png');

  await client.evaluate(`document.querySelector('#benchmark').scrollIntoView({ behavior: 'instant' })`);
  await pause(700);
  await snap('after-home-bench-dark.png');

  await client.evaluate(`document.querySelector('.lp-bento').scrollIntoView({ behavior: 'instant' })`);
  await pause(900);
  await snap('after-home-bento-dark.png');

  await client.evaluate(`document.querySelector('.lp-github-row').scrollIntoView({ behavior: 'instant' })`);
  await pause(900);
  await snap('after-home-footer-dark.png');

  // 4. Desktop Light + Dark WCAG AA contrast verification on key surfaces
  for (const scheme of ['dark', 'light']) {
    await setMedia(scheme, 'reduce');
    await goto(BASE_URL, 400);
    const palette = await client.evaluate(`(() => {
      const recoCard = document.querySelector('.lp-dl-card[data-recommended]');
      const alt = recoCard?.querySelector('.lp-dl-alt');
      const reco = recoCard?.querySelector('.lp-dl-reco');
      const cellLink = document.querySelector('.lp-cell-link');
      const cell = cellLink?.closest('.lp-cell');
      const mapLink = document.querySelector('.lp-next-col a');
      const mapGrid = document.querySelector('.lp-next-grid');
      return {
        theme: document.documentElement.dataset.theme,
        recoCardBg: recoCard ? getComputedStyle(recoCard).backgroundColor : null,
        altColor: alt ? getComputedStyle(alt).color : null,
        recoColor: reco ? getComputedStyle(reco).color : null,
        cellBg: cell ? getComputedStyle(cell).backgroundColor : null,
        cellLinkColor: cellLink ? getComputedStyle(cellLink).color : null,
        mapBg: mapGrid ? getComputedStyle(mapGrid).backgroundColor : null,
        mapLinkColor: mapLink ? getComputedStyle(mapLink).color : null,
      };
    })()`);
    assert.equal(palette.theme, scheme, `auto theme matches ${scheme} OS scheme`);
    if (palette.recoCardBg && palette.altColor) {
      const altRatio = contrastRatio(palette.altColor, palette.recoCardBg);
      assert.ok(altRatio >= 4.5, `${scheme} recommended card alt link contrast >= 4.5 (got ${altRatio.toFixed(2)})`);
    }
    const cellRatio = contrastRatio(palette.cellLinkColor, palette.cellBg);
    assert.ok(cellRatio >= 4.5, `${scheme} bento link contrast >= 4.5 (got ${cellRatio.toFixed(2)})`);
    const mapRatio = contrastRatio(palette.mapLinkColor, palette.mapBg);
    assert.ok(mapRatio >= 4.5, `${scheme} docs map link contrast >= 4.5 (got ${mapRatio.toFixed(2)})`);
  }

  // Light mode screenshots + Theme cycle check (disable cache so first-visit lazy fetch is verified cleanly)
  await setMedia('light', 'no-preference');
  await client.send('Network.setCacheDisabled', { cacheDisabled: true });
  await goto(BASE_URL, 1300);
  await client.send('Network.setCacheDisabled', { cacheDisabled: false });
  const lightHeroBg = await client.evaluate(`(() => {
    const img = document.querySelector('.lp-field-photo .lp-field-light');
    const darkImg = document.querySelector('.lp-field-photo .lp-field-dark');
    const fetchedOcean = performance.getEntriesByType('resource')
      .filter((e) => /hero-ocean-/.test(e.name))
      .map((e) => e.name);
    return {
      loaded: Boolean(img?.complete && img?.naturalWidth > 0),
      visible: img ? getComputedStyle(img).display !== 'none' : false,
      priority: img?.fetchPriority ?? '',
      darkLazy: darkImg?.loading ?? '',
      fetchedOcean,
    };
  })()`);
  assert.equal(lightHeroBg.loaded, true, 'light hero ocean backdrop loads');
  assert.equal(lightHeroBg.visible, true, 'light hero ocean backdrop is visible in light mode');
  assert.equal(lightHeroBg.priority, 'high', 'active light hero ocean backdrop gets high fetchpriority');
  assert.equal(lightHeroBg.darkLazy, 'lazy', 'inactive dark hero ocean backdrop stays lazy on light initial load');
  assert.ok(
    lightHeroBg.fetchedOcean.some((u) => u.includes('hero-ocean-light')),
    `light hero ocean image fetched (${JSON.stringify(lightHeroBg.fetchedOcean)})`
  );
  assert.ok(
    !lightHeroBg.fetchedOcean.some((u) => u.includes('hero-ocean-dark')),
    `hidden dark hero ocean image not eagerly fetched in light mode (${JSON.stringify(lightHeroBg.fetchedOcean)})`
  );
  await snap('after-home-hero-light.png');

  await client.evaluate(`document.querySelector('#download').scrollIntoView({ behavior: 'instant' })`);
  await pause(700);
  await snap('after-home-download-light.png');

  await client.evaluate(`document.querySelector('#benchmark').scrollIntoView({ behavior: 'instant' })`);
  await pause(700);
  await snap('after-home-bench-light.png');

  await client.evaluate(`document.querySelector('.lp-bento').scrollIntoView({ behavior: 'instant' })`);
  await pause(900);
  await snap('after-home-bento-light.png');

  await client.evaluate(`document.querySelector('.lp-github-row').scrollIntoView({ behavior: 'instant' })`);
  await pause(900);
  await snap('after-home-footer-light.png');

  await client.evaluate(`window.scrollTo(0, 0)`);
  await pause(200);
  const cycleStates = await client.evaluate(`(async () => {
    const btn = document.querySelector('.right-group .theme-cycle');
    const out = [btn.dataset.themeValue + ':' + document.documentElement.dataset.theme];
    for (let i = 0; i < 3; i++) {
      btn.click();
      await new Promise((r) => setTimeout(r, 650));
      out.push(btn.dataset.themeValue + ':' + document.documentElement.dataset.theme);
    }
    return out;
  })()`);
  assert.deepEqual(cycleStates, ['auto:light', 'light:light', 'dark:dark', 'auto:light']);

  // Rapid theme toggle (light -> dark -> auto during an active transition) must not leak data-theme-vt
  const rapidToggle = await client.evaluate(`(async () => {
    const btn = document.querySelector('.right-group .theme-cycle');
    const waitFor = async (predicate, timeoutMs) => {
      const deadline = performance.now() + timeoutMs;
      while (!predicate() && performance.now() < deadline) {
        await new Promise((r) => setTimeout(r, 16));
      }
      return predicate();
    };
    btn.click(); // auto(light) -> light (no VT)
    btn.click(); // light -> dark (VT 1)
    await waitFor(() => btn.dataset.themeValue === 'dark' && document.documentElement.dataset.theme === 'dark', 1000);
    btn.click(); // dark -> auto(light) (aborts VT 1, starts VT 2)
    await waitFor(
      () => btn.dataset.themeValue === 'auto'
        && document.documentElement.dataset.theme === 'light'
        && !document.documentElement.hasAttribute('data-theme-vt'),
      5000,
    );
    return {
      btnVal: btn.dataset.themeValue,
      theme: document.documentElement.dataset.theme,
      hasVtAfter: document.documentElement.hasAttribute('data-theme-vt'),
    };
  })()`);
  assert.deepEqual(rapidToggle, { btnVal: 'auto', theme: 'light', hasVtAfter: false });

  // 5. Short viewport (1280x360) desktop dropdown keyboard scroll + highlight tracking
  await setViewport(1280, 360, false);
  await setMedia('dark', 'reduce');
  await goto(`${BASE_URL}getting-started/`, 300);
  const shortNav = await client.evaluate(`(async () => {
    const btn = document.querySelector('[aria-controls="nav-drop-0"]');
    btn.click();
    await new Promise((r) => setTimeout(r, 100));
    const panel = document.querySelector('#nav-drop-0 .nav-panel');
    const links = [...panel.querySelectorAll('ul a')];
    links[links.length - 1].focus();
    await new Promise((r) => setTimeout(r, 100));
    const rect = panel.getBoundingClientRect();
    const linkRect = document.activeElement.getBoundingClientRect();
    const hlRect = panel.querySelector('.nav-hl').getBoundingClientRect();
    return {
      panelBottom: rect.bottom,
      viewportH: innerHeight,
      overflowY: getComputedStyle(panel).overflowY,
      scrollTop: panel.scrollTop,
      linkInView: linkRect.top >= rect.top - 1 && linkRect.bottom <= rect.bottom + 1,
      hlDeltaY: Math.abs(hlRect.top - linkRect.top),
    };
  })()`);
  assert.ok(
    shortNav.panelBottom <= shortNav.viewportH + 1,
    `short viewport dropdown fits (${JSON.stringify(shortNav)})`
  );
  assert.equal(shortNav.overflowY, 'auto', 'short viewport dropdown scrolls');
  assert.ok(
    shortNav.scrollTop > 0 && shortNav.linkInView,
    `last link scrolled into view (${JSON.stringify(shortNav)})`
  );
  assert.ok(shortNav.hlDeltaY <= 2, `sliding highlight stays aligned after scroll (delta ${shortNav.hlDeltaY})`);

  // 6. Desktop & tablet header containment check (800px, 1024px, 1152px, 1280px)
  for (const width of [800, 1024, 1152, 1280]) {
    await setViewport(width, 900, false);
    await setMedia('dark', 'reduce');
    await goto(BASE_URL, 300);
    const overflows = await client.evaluate(`(() => {
      const bar = document.querySelector('header.header > .header');
      const barRect = bar.getBoundingClientRect();
      return [...bar.children]
        .filter((el) => getComputedStyle(el).display !== 'none')
        .map((el) => {
          const r = el.getBoundingClientRect();
          return { name: el.className, left: r.left - barRect.left, right: r.right - barRect.right };
        })
        .filter((item) => item.left < -1 || item.right > 1);
    })()`);
    assert.deepEqual(overflows, [], `no header overflow at ${width}px`);
  }

  // 7. Desktop Docs page (Dark + Light)
  await setViewport(1440, 900, false);
  await setMedia('dark', 'no-preference');
  await goto(`${BASE_URL}getting-started/`, 400);
  await snap('after-docs-dark.png');

  await setMedia('light', 'no-preference');
  await goto(`${BASE_URL}getting-started/`, 400);
  await snap('after-docs-light.png');

  // 8. Mobile Home (390x844) + Mobile Splash Menu empty-space click + Escape
  await setViewport(390, 844, true);
  await setMedia('dark', 'no-preference');
  await goto(BASE_URL, 1300);
  const mobileHome = await client.evaluate(`(() => {
    const bar = document.querySelector('header.header > .header');
    const barRect = bar.getBoundingClientRect();
    const menuBtn = document.querySelector('.lp-menu-btn');
    const gh = document.querySelector('.github-link');
    const mr = menuBtn.getBoundingClientRect();
    const gr = gh.getBoundingClientRect();
    return {
      overflowX: document.documentElement.scrollWidth - innerWidth,
      menuInsideBar: mr.right <= barRect.right + 1 && mr.left >= barRect.left - 1,
      ghInsideBar: gr.right <= barRect.right + 1,
      noOverlap: gr.right <= mr.left + 1,
    };
  })()`);
  assert.ok(mobileHome.overflowX <= 1, `no mobile horizontal overflow (got ${mobileHome.overflowX})`);
  assert.equal(mobileHome.menuInsideBar, true, 'mobile splash menu button fits inside header');
  assert.equal(mobileHome.ghInsideBar, true, 'mobile GitHub button fits inside header');
  assert.equal(mobileHome.noOverlap, true, 'mobile GitHub button does not overlap menu button');
  await snap('after-home-mobile-dark.png');

  await client.evaluate(`(() => { const b = document.querySelector('.lp-menu-btn'); b.focus(); b.click(); })()`);
  await pause(500);
  assert.equal(
    await client.evaluate(`document.querySelector('.lp-menu-btn').getAttribute('aria-expanded')`),
    'true',
    'mobile splash menu opens'
  );
  // Click empty space at bottom of mobile splash menu — must stay open!
  await client.send('Input.dispatchMouseEvent', {
    type: 'mousePressed',
    x: 200,
    y: 760,
    button: 'left',
    clickCount: 1,
  });
  await client.send('Input.dispatchMouseEvent', {
    type: 'mouseReleased',
    x: 200,
    y: 760,
    button: 'left',
    clickCount: 1,
  });
  await pause(250);
  assert.equal(
    await client.evaluate(`document.querySelector('.lp-menu-btn').getAttribute('aria-expanded')`),
    'true',
    'clicking empty space inside mobile menu keeps it open'
  );
  await snap('after-home-mobile-menu.png');

  await client.evaluate(`document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }))`);
  await pause(200);
  assert.equal(
    await client.evaluate(`document.querySelector('.lp-menu-btn').getAttribute('aria-expanded')`),
    'false',
    'Escape closes mobile splash menu'
  );

  // 8b. Mobile Light Home (390x844) — light ocean backdrop loads & renders cleanly
  await setMedia('light', 'no-preference');
  await goto(BASE_URL, 1300);
  const mobileLightHero = await client.evaluate(`(() => {
    const img = document.querySelector('.lp-field-photo .lp-field-light');
    return {
      loaded: Boolean(img?.complete && img?.naturalWidth > 0),
      visible: img ? getComputedStyle(img).display !== 'none' : false,
      overflowX: document.documentElement.scrollWidth - innerWidth,
    };
  })()`);
  assert.equal(mobileLightHero.loaded, true, 'mobile light hero ocean backdrop loads');
  assert.equal(mobileLightHero.visible, true, 'mobile light hero ocean backdrop is visible');
  assert.ok(mobileLightHero.overflowX <= 1, `no mobile light horizontal overflow (got ${mobileLightHero.overflowX})`);
  await snap('after-home-mobile-light.png');

  // 9. Mobile Docs page (320px, 390px, 799px) — centered Starlight menu button, clear gap, ThemeSelect sync
  for (const width of [320, 390, 799]) {
    await setViewport(width, 844, true);
    await setMedia('dark', 'reduce');
    await goto(`${BASE_URL}getting-started/`, 300);
    const hit = await client.evaluate(`(() => {
      const bar = document.querySelector('header.header > .header').getBoundingClientRect();
      const gh = document.querySelector('.github-link');
      const menu = document.querySelector('starlight-menu-button button');
      const gr = gh.getBoundingClientRect();
      const mr = menu.getBoundingClientRect();
      const el = document.elementFromPoint(gr.left + gr.width / 2, gr.top + gr.height / 2);
      return {
        receivesPointer: Boolean(el && gh.contains(el)),
        gap: mr.left - gr.right,
        midYDelta: Math.abs((mr.top + mr.bottom) / 2 - (bar.top + bar.bottom) / 2),
      };
    })()`);
    assert.equal(hit.receivesPointer, true, `GitHub link clickable at ${width}px`);
    assert.ok(
      hit.gap >= 2,
      `GitHub link has breathing room from Starlight menu at ${width}px (gap=${hit.gap.toFixed(1)}px)`
    );
    assert.ok(
      hit.midYDelta <= 1,
      `Starlight menu button vertically centered in header at ${width}px (delta=${hit.midYDelta.toFixed(1)}px)`
    );
    if (width === 390) await snap('after-docs-mobile-dark.png');
  }

  const themeSync = await client.evaluate(`(async () => {
    const select = document.querySelector('starlight-theme-select select');
    const cycleBtn = document.querySelector('.theme-cycle');
    if (!select) return { hasSelect: false };
    select.value = 'light';
    select.dispatchEvent(new Event('change', { bubbles: true }));
    await new Promise((r) => setTimeout(r, 100));
    const afterLight = { theme: document.documentElement.dataset.theme, btn: cycleBtn?.dataset.themeValue };
    select.value = 'auto';
    select.dispatchEvent(new Event('change', { bubbles: true }));
    await new Promise((r) => setTimeout(r, 100));
    return { hasSelect: true, afterLight };
  })()`);
  if (themeSync.hasSelect) {
    assert.equal(themeSync.afterLight.theme, 'light', 'Starlight ThemeSelect switches theme');
    assert.equal(themeSync.afterLight.btn, 'light', 'Header theme-cycle syncs with Starlight ThemeSelect');
  }

  // 10. Mocked GitHub Releases API live asset substitution check via CDP Fetch
  await setViewport(1440, 900, false);
  await setMedia('dark', 'reduce');
  await client.send('Fetch.enable', {
    patterns: [{ urlPattern: 'https://api.github.com/repos/*/releases*' }],
  });
  const unsubFetch = client.on('Fetch.requestPaused', async (ev) => {
    const body = JSON.stringify([
      {
        tag_name: 'voice-runtime-v0.1.0',
        draft: false,
        prerelease: false,
        assets: [
          {
            name: 'voice-runtime-darwin-arm64.tar.gz',
            browser_download_url:
              'https://github.com/AquilaXk/easyhub/releases/download/voice-runtime-v0.1.0/voice-runtime-darwin-arm64.tar.gz',
          },
        ],
      },
      {
        tag_name: 'v0.1.0',
        draft: false,
        prerelease: false,
        assets: [
          {
            name: 'easyhub-desktop-mac-arm64.dmg',
            browser_download_url:
              'https://github.com/AquilaXk/easyhub/releases/download/v0.1.0/easyhub-desktop-mac-arm64.dmg',
          },
          {
            name: 'easyhub-desktop-win-x64.exe',
            browser_download_url:
              'https://github.com/AquilaXk/easyhub/releases/download/v0.1.0/easyhub-desktop-win-x64.exe',
          },
        ],
      },
    ]);
    await client.send('Fetch.fulfillRequest', {
      requestId: ev.requestId,
      responseCode: 200,
      responseHeaders: [
        { name: 'content-type', value: 'application/json' },
        { name: 'access-control-allow-origin', value: '*' },
      ],
      body: Buffer.from(body).toString('base64'),
    });
  });
  await goto(BASE_URL, 500);
  const releaseMatch = await client.evaluate(`(() => {
    const macHref = document.querySelector('[data-lp-asset="macArm64"]')?.getAttribute('href');
    const winHref = document.querySelector('[data-lp-asset="winX64"]')?.getAttribute('href');
    const versionWrap = document.querySelector('[data-lp-version-wrap]');
    const version = document.querySelector('[data-lp-version]')?.textContent?.trim();
    return { macHref, winHref, versionHidden: versionWrap?.hidden, version };
  })()`);
  unsubFetch();
  await client.send('Fetch.disable');
  assert.equal(
    releaseMatch.macHref,
    'https://github.com/AquilaXk/easyhub/releases/download/v0.1.0/easyhub-desktop-mac-arm64.dmg'
  );
  assert.equal(
    releaseMatch.winHref,
    'https://github.com/AquilaXk/easyhub/releases/download/v0.1.0/easyhub-desktop-win-x64.exe'
  );
  assert.equal(releaseMatch.versionHidden, false, 'release version label unhides when desktop release found');
  assert.equal(releaseMatch.version, 'v0.1.0', 'release version shows desktop tag, not voice-runtime tag');

  // 11. Handheld UA check: iPhone must not get macOS desktop recommendation
  await setViewport(390, 844, true);
  await setMedia('dark', 'reduce');
  await client.send('Emulation.setUserAgentOverride', {
    userAgent:
      'Mozilla/5.0 (iPhone; CPU iPhone OS 18_0 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.0 Mobile/15E148 Safari/604.1',
  });
  await goto(BASE_URL, 300);
  const iphoneCheck = await client.evaluate(`(() => {
    const label = document.getElementById('lp-hero-download-label')?.textContent?.trim();
    const recommended = document.querySelectorAll('.lp-dl-card[data-recommended]').length;
    const visibleCards = document.querySelectorAll('.lp-dl-grid .lp-dl-card').length;
    return { label, recommended, visibleCards };
  })()`);
  assert.equal(iphoneCheck.label, 'Download', 'iPhone keeps generic Download label');
  assert.equal(iphoneCheck.recommended, 0, 'iPhone does not flag macOS as recommended');
  assert.equal(iphoneCheck.visibleCards, 3, 'iPhone shows all 3 desktop platform cards');
  await client.send('Emulation.setUserAgentOverride', { userAgent: '' });

  // 12. Reduced motion check: static headline visible, no opacity-0 reveals stuck
  await setViewport(1440, 900, false);
  await setMedia('dark', 'reduce');
  await goto(BASE_URL, 300);
  const reducedCheck = await client.evaluate(`(() => {
    const staticDrum = document.querySelector('.lp-drum-static');
    const hasClMotion = document.documentElement.classList.contains('cl-motion');
    const hiddenCells = [...document.querySelectorAll('.lp-cell, .lp-dl-card')]
      .filter((el) => Number(getComputedStyle(el).opacity) < 1).length;
    return {
      staticVisible: getComputedStyle(staticDrum).display !== 'none',
      hasClMotion,
      hiddenCells,
    };
  })()`);
  assert.equal(reducedCheck.staticVisible, true, 'reduced motion shows static Solo · Swarm');
  assert.equal(reducedCheck.hasClMotion, false, 'reduced motion does not attach cl-motion');
  assert.equal(reducedCheck.hiddenCells, 0, 'reduced motion leaves zero hidden cards');

  assert.deepEqual(exceptions, [], `zero runtime exceptions during E2E suite (got ${JSON.stringify(exceptions)})`);
  console.log(
    'All browser E2E, keyboard, WCAG contrast, WebGL2, release-API, layout, theme, responsive, and reduced-motion checks passed.'
  );
} finally {
  if (client) await client.close().catch(() => {});
  await stopChrome();
  try {
    rmSync(PROFILE_DIR, { recursive: true, force: true });
  } catch {
    // best-effort cleanup of the temporary browser profile
  }
}
