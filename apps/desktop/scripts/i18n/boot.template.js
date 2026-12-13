// The language helpers and the small recovery catalog are prepended by i18n:sync.
// Resolve outside the installed-app branch: browser tabs and Electron need the
// same preference when the main application bundle cannot boot.
var easyhubStoredLanguage;
try {
  easyhubStoredLanguage = localStorage.getItem(UI_LANGUAGE_STORAGE_KEY);
} catch (error) {}
var easyhubUiLanguage = selectUiLanguage(
  easyhubStoredLanguage,
  navigator.languages && navigator.languages.length ? navigator.languages : [navigator.language]
);
document.documentElement.lang = easyhubUiLanguage;
function bootT(key) {
  return (BOOT_UI_CATALOGS[easyhubUiLanguage] || {})[key] || key;
}

var easyhubSurface = null;
if (!/Electron/i.test(navigator.userAgent)) {
  easyhubSurface = readSurfaceProbe(navigator, window);
  const easyhubViewport = document.querySelector('meta[name="viewport"]');
  if (easyhubViewport) {
    easyhubViewport.setAttribute(
      'content',
      'width=device-width, initial-scale=1.0, minimum-scale=1.0, maximum-scale=1.0, user-scalable=no, viewport-fit=cover, interactive-widget=resizes-content'
    );
  }
  const easyhubLayoutWidth = Number(window.innerWidth) || Number(document.documentElement.clientWidth) || 0;
  if (usesPhoneLayout(easyhubSurface, easyhubLayoutWidth)) {
    document.documentElement.dataset.easyhubMobileTabs = '';
    if (isIosDevice(easyhubSurface)) document.documentElement.dataset.easyhubIosWeb = '';
  }
}

// First-paint theme: resolve the stored preference before any CSS evaluates.
// Pin the dark default before reading storage: the document also accepts light,
// so Android can otherwise show light system chrome until the app mounts.
document.documentElement.style.colorScheme = 'dark';
var easyhubLight = false;
try {
  const easyhubThemePref = localStorage.getItem('easyhub.desktop-theme-preference');
  easyhubLight =
    easyhubThemePref === 'white' ||
    (easyhubThemePref === 'system' && window.matchMedia && window.matchMedia('(prefers-color-scheme: light)').matches);
  // Match App's default: only an explicit System choice follows the OS.
  // Fresh profiles and the retired Gray preference both start dark.
  if (easyhubLight) {
    document.documentElement.dataset.easyhubTheme = 'light';
    document.documentElement.style.colorScheme = 'light';
  }
} catch (error) {
  /* default dark */
}

var easyhubBootSig = '';
try {
  const easyhubSigHost = document.getElementById('easyhub-first-screen');
  const easyhubSigLinks =
    easyhubSigHost && easyhubSigHost.content ? easyhubSigHost.content.querySelectorAll('link[rel="modulepreload"]') : [];
  let easyhubSigHash = 0;
  for (let easyhubSigIndex = 0; easyhubSigIndex < easyhubSigLinks.length; easyhubSigIndex += 1) {
    const easyhubSigHref = easyhubSigLinks[easyhubSigIndex].getAttribute('href') || '';
    for (let easyhubSigChar = 0; easyhubSigChar < easyhubSigHref.length; easyhubSigChar += 1) {
      easyhubSigHash = (easyhubSigHash * 31 + easyhubSigHref.charCodeAt(easyhubSigChar)) | 0;
    }
  }
  if (easyhubSigLinks.length) easyhubBootSig = String(easyhubSigHash);
} catch (error) {
  /* an unreadable hint list is a build nothing is recorded for */
}
window.easyhubBootSig = easyhubBootSig;
window.easyhubThemeInputs = () => {
  var preference = '';
  var userTheme = '';
  var systemLight = false;
  try {
    preference = localStorage.getItem('easyhub.desktop-theme-preference') || '';
    userTheme = localStorage.getItem('easyhub.desktop.user-theme.v1') || '';
    systemLight = Boolean(window.matchMedia && window.matchMedia('(prefers-color-scheme: light)').matches);
  } catch (error) {
    /* unreadable storage resolves like a fresh profile */
  }
  return preference + '|' + (systemLight ? '1' : '0') + '|' + userTheme;
};
var easyhubSkinned = false;
var easyhubUserThemed = false;
try {
  const easyhubBootRaw = localStorage.getItem('easyhub.desktop.skin-boot.v1');
  const easyhubBoot = easyhubBootRaw ? JSON.parse(easyhubBootRaw) : null;
  const easyhubBootSkin = easyhubBoot && easyhubBoot.skin;
  const easyhubBootTheme = easyhubBoot && easyhubBoot.userTheme;
  let easyhubBootPicture = '';
  let easyhubBootAttributes = null;
  let easyhubBootVars = null;
  let easyhubBootImage = null;
  let easyhubBootValid =
    Boolean(easyhubBoot) &&
    easyhubBoot.v === 1 &&
    easyhubBoot.sig === easyhubBootSig &&
    easyhubBoot.inputs === window.easyhubThemeInputs() &&
    Boolean(easyhubBootSkin || easyhubBootTheme);
  if (easyhubBootValid && easyhubBootSkin) {
    easyhubBootAttributes = easyhubBootSkin.attributes;
    easyhubBootVars = easyhubBootSkin.vars;
    easyhubBootImage = easyhubBootSkin.image;
    easyhubBootValid =
      Boolean(easyhubBootAttributes) &&
      typeof easyhubBootAttributes['data-easyhub-skin'] === 'string' &&
      Boolean(easyhubBootVars) &&
      Object.keys(easyhubBootAttributes).every(
        (name) => /^data-easyhub-skin(-plate|-photo)?$/.test(name) && typeof easyhubBootAttributes[name] === 'string'
      ) &&
      Object.keys(easyhubBootVars).every(
        (name) => /^--mx-skin-[a-z0-9-]+$/.test(name) && typeof easyhubBootVars[name] === 'string'
      );
    if (easyhubBootValid && easyhubBootImage) {
      if (typeof easyhubBootImage.url === 'string') {
        easyhubBootValid = /^url\("[^"\\]*"\)$/.test(easyhubBootImage.url);
        easyhubBootPicture = easyhubBootImage.url;
      } else {
        // A custom picture stays under its own key (a data URL too large to copy).
        const easyhubBootCustom =
          easyhubBootImage.custom === 'easyhub.desktop.skin-custom-image.v1'
            ? localStorage.getItem(easyhubBootImage.custom)
            : null;
        easyhubBootValid = Boolean(easyhubBootCustom);
        easyhubBootPicture = 'url("' + easyhubBootCustom + '")';
      }
    }
  }
  if (easyhubBootValid && easyhubBootTheme) {
    easyhubBootValid =
      typeof easyhubBootTheme.id === 'string' && typeof easyhubBootTheme.css === 'string' && easyhubBootTheme.id !== '';
  }
  if (easyhubBootValid) {
    const easyhubBootRoot = document.documentElement;
    // The appearance the recorded values were computed for (a single-appearance
    // user theme can differ from the stored preference).
    if (easyhubBoot.themeId === 'basic' || easyhubBoot.themeId === 'light') {
      easyhubLight = easyhubBoot.themeId === 'light';
      easyhubBootRoot.dataset.easyhubTheme = easyhubBoot.themeId;
      easyhubBootRoot.style.colorScheme = easyhubLight ? 'light' : 'dark';
    }
    if (easyhubBootSkin) {
      for (var easyhubBootName in easyhubBootAttributes) {
        easyhubBootRoot.setAttribute(easyhubBootName, easyhubBootAttributes[easyhubBootName]);
      }
      for (var easyhubBootVar in easyhubBootVars) {
        easyhubBootRoot.style.setProperty(easyhubBootVar, easyhubBootVars[easyhubBootVar]);
      }
      if (easyhubBootPicture) {
        easyhubBootRoot.style.setProperty('--mx-skin-image', easyhubBootPicture);
        // Fetch and decode the picture now, not when the bundle's CSS first asks for it.
        const easyhubPictureImage = new Image();
        easyhubPictureImage.src = easyhubBootPicture.slice(5, -2);
        if (easyhubPictureImage.decode) easyhubPictureImage.decode().catch(() => {});
        window.easyhubBootPictureImage = easyhubPictureImage;
      }
      // The picture needs its plates in the SAME frame: until the app mounts
      // (#root is empty) the frame and veil plates are drawn over it here. The
      // boot cover (19-studio.css) wears the identical wash once it exists.
      const easyhubWashSheet = document.createElement('style');
      easyhubWashSheet.id = 'easyhub-boot-skin';
      easyhubWashSheet.textContent =
        'html[data-easyhub-skin] body::after{content:"";position:fixed;z-index:-1;inset:0;pointer-events:none;opacity:0;' +
        'background:linear-gradient(var(--mx-skin-veil),var(--mx-skin-veil)),var(--mx-skin-frame)}' +
        'html[data-easyhub-skin] body:has(> #root:empty)::after{opacity:1}';
      document.head.appendChild(easyhubWashSheet);
      easyhubSkinned = true;
    }
    if (easyhubBootTheme) {
      easyhubBootRoot.dataset.easyhubUserTheme = easyhubBootTheme.id;
      const easyhubThemeSheet = document.createElement('style');
      easyhubThemeSheet.id = 'easyhub-user-theme';
      easyhubThemeSheet.textContent = easyhubBootTheme.css;
      document.head.appendChild(easyhubThemeSheet);
      easyhubUserThemed = true;
    }
  }
} catch (error) {
  /* a corrupt record paints nothing here; the bundle paints the skin later */
}

// Desktop-only hints (the Seti file-icon font) are kept out of the parsed head
// so a phone never fetches them ahead of its relay transport; Electron
// promotes them here, at the point in the parse where the markup used to.
if (/Electron/i.test(navigator.userAgent)) {
  const easyhubDesktopHintHost = document.getElementById('easyhub-first-screen');
  const easyhubDesktopHints =
    easyhubDesktopHintHost && easyhubDesktopHintHost.content
      ? easyhubDesktopHintHost.content.querySelectorAll('link[data-easyhub-surface="desktop"]')
      : [];
  for (let easyhubDesktopIndex = 0; easyhubDesktopIndex < easyhubDesktopHints.length; easyhubDesktopIndex += 1) {
    document.head.appendChild(document.importNode(easyhubDesktopHints[easyhubDesktopIndex], true));
  }
}

var easyhubInstalledApp = false;
try {
  easyhubInstalledApp =
    easyhubSurface !== null &&
    isTouchDevice(easyhubSurface) &&
    Boolean(
      (window.matchMedia && window.matchMedia('(display-mode: standalone)').matches) || navigator.standalone === true
    );
} catch (error) {
  /* an unreadable display mode is treated as a browser tab */
}
try {
  if (!easyhubInstalledApp) easyhubInstalledApp = localStorage.getItem('easyhub.directBrowser') === '1';
} catch (error) {
  /* storage this origin cannot read holds no direct-connect mark */
}
if (easyhubInstalledApp) {
  const easyhubHintHost = document.getElementById('easyhub-first-screen');
  const easyhubHints = easyhubHintHost && easyhubHintHost.content ? easyhubHintHost.content.querySelectorAll('link') : [];
  // Locale chunks stay inert in the template; only this device's catalog
  // joins the first network fan-out.
  for (let easyhubHintIndex = 0; easyhubHintIndex < easyhubHints.length; easyhubHintIndex += 1) {
    const easyhubHint = easyhubHints[easyhubHintIndex];
    const easyhubHintLocale = easyhubHint.getAttribute('data-easyhub-locale');
    if (easyhubHintLocale && easyhubHintLocale !== easyhubUiLanguage) continue;
    if (easyhubHint.hasAttribute('data-easyhub-surface')) continue;
    const easyhubLink = document.createElement('link');
    easyhubLink.rel = easyhubHint.getAttribute('rel');
    if (easyhubHint.hasAttribute('crossorigin')) easyhubLink.crossOrigin = 'anonymous';
    if (easyhubHint.hasAttribute('fetchpriority')) {
      easyhubLink.setAttribute('fetchpriority', easyhubHint.getAttribute('fetchpriority'));
    }
    // The bundle's module-preload helper skips a dependency only when a link's href attribute equals the absolute URL.
    easyhubLink.href = new URL(easyhubHint.getAttribute('href'), document.baseURI).href;
    document.head.appendChild(easyhubLink);
  }
  const easyhubGate = document.createElement('style');
  easyhubGate.id = 'easyhub-boot-gate';
  // Colours: --mx-window-band of each theme in desktop/01-tokens.css.
  const easyhubGateBand = easyhubLight ? '#f7f7f7' : '#181818';
  easyhubGate.textContent =
    'html[data-easyhub-booting]{background:' +
    (easyhubSkinned
      ? 'var(--mx-skin-tint,' + easyhubGateBand + ')'
      : easyhubUserThemed
        ? 'var(--mx-window-band,' + easyhubGateBand + ')'
        : easyhubGateBand) +
    '}' +
    (easyhubSkinned
      ? // The boot wash (above) stays through the gate and fades out with the
        // reveal, in step with #root fading in.
        'html[data-easyhub-skin] body::after{transition:opacity 160ms ease-out}' +
        'html[data-easyhub-booting][data-easyhub-skin] body::after{opacity:1}'
      : '') +
    'html[data-easyhub-booting] #root{opacity:0}' +
    '#root{transition:opacity 160ms ease-out}';
  document.documentElement.dataset.easyhubBooting = '';
  document.head.appendChild(easyhubGate);
  let easyhubGateTimer = 0;
  window.easyhubRevealApp = () => {
    if (easyhubGateTimer) {
      clearTimeout(easyhubGateTimer);
      easyhubGateTimer = 0;
    }
    if (!document.documentElement.hasAttribute('data-easyhub-booting')) return;
    document.documentElement.removeAttribute('data-easyhub-booting');
    // Drop the gate once the fade has run: nothing below it needs a permanent
    // transition on #root.
    setTimeout(() => {
      if (easyhubGate.parentNode) easyhubGate.parentNode.removeChild(easyhubGate);
    }, 400);
  };
  // A bundle that never boots must not leave a blank band on screen.
  easyhubGateTimer = setTimeout(() => {
    window.easyhubRevealApp();
  }, 30000);
}

// Surface bundle failures on remote browsers where devtools may be unavailable.
(() => {
  var errors = [];
  var settled = false;
  var deadlineReached = false;
  var previousFocus = null;
  function clearOverlay() {
    var layer = document.getElementById('easyhub-boot-error');
    if (layer) {
      const restoreFocus = layer.contains(document.activeElement);
      layer.remove();
      if (restoreFocus && previousFocus && previousFocus.isConnected) previousFocus.focus();
    }
  }
  function hasStarted() {
    var root = document.getElementById('root');
    return Boolean(root && root.childElementCount > 0);
  }
  // Only the start-up dialog shows these: once the app has started, none is kept.
  function keep(text) {
    if (settled) return false;
    errors.push(text);
    return true;
  }
  var observer = new MutationObserver(() => {
    if (hasStarted()) {
      settled = true;
      clearOverlay();
      observer.disconnect();
    } else if (document.getElementById('easyhub-remote-pairing')) {
      clearOverlay();
    }
  });
  observer.observe(document.documentElement, { childList: true, subtree: true });
  function overlay() {
    if (!deadlineReached || !document.body || settled || hasStarted()) return;
    if (document.getElementById('easyhub-remote-pairing')) {
      clearOverlay();
      return;
    }
    // The boot gate hides #root, so a failure message must not sit behind a
    // reveal that will never arrive.
    if (window.easyhubRevealApp) window.easyhubRevealApp();
    var div = document.getElementById('easyhub-boot-error');
    if (!div) {
      div = document.createElement('div');
      div.id = 'easyhub-boot-error';
      div.style.cssText =
        'position:fixed;inset:0;z-index:99999;padding:24px;overflow:auto;' +
        'display:grid;place-items:center;background:rgba(0,0,0,.45);' +
        'color:#e9e9e9;font:400 14px/22px system-ui,sans-serif;';
      const card = document.createElement('div');
      card.setAttribute('role', 'alertdialog');
      card.setAttribute('aria-modal', 'true');
      card.setAttribute('aria-labelledby', 'easyhub-boot-title');
      card.setAttribute('aria-describedby', 'easyhub-boot-description');
      card.style.cssText =
        'box-sizing:border-box;width:100%;max-width:400px;' +
        'padding:24px;border:1px solid #444;border-radius:16px;background:#202024;';
      const title = document.createElement('h2');
      title.id = 'easyhub-boot-title';
      title.style.cssText = 'margin:0 0 12px;font-size:18px;';
      title.textContent = bootT('Connection is taking longer than expected');
      const description = document.createElement('p');
      description.id = 'easyhub-boot-description';
      description.textContent = bootT('The app could not start within 30 seconds. You can keep waiting or try again.');
      const details = document.createElement('details');
      details.hidden = true;
      const summary = document.createElement('summary');
      summary.textContent = bootT('Error details');
      const errorText = document.createElement('pre');
      errorText.style.cssText = 'white-space:pre-wrap;overflow-wrap:anywhere;max-height:180px;overflow:auto;';
      details.appendChild(summary);
      details.appendChild(errorText);
      const retry = document.createElement('button');
      retry.type = 'button';
      retry.textContent = bootT('Try again');
      retry.style.cssText =
        'width:100%;margin-top:16px;padding:12px;border:0;border-radius:8px;' +
        'background:#e9e9e9;color:#171719;font:inherit;cursor:pointer;';
      retry.addEventListener('click', () => {
        window.location.reload();
      });
      card.appendChild(title);
      card.appendChild(description);
      card.appendChild(details);
      card.appendChild(retry);
      // Keep keyboard focus inside the modal while recovery remains pending.
      card.addEventListener('keydown', (event) => {
        if (event.key !== 'Tab') return;
        if (details.hidden) {
          event.preventDefault();
          retry.focus();
        } else if (event.shiftKey && document.activeElement === summary) {
          event.preventDefault();
          retry.focus();
        } else if (!event.shiftKey && document.activeElement === retry) {
          event.preventDefault();
          summary.focus();
        }
      });
      div.appendChild(card);
      previousFocus = document.activeElement;
      document.body.appendChild(div);
      retry.focus();
    }
    var detailPanel = div.querySelector('details');
    detailPanel.hidden = errors.length === 0;
    div.querySelector('pre').textContent = errors.join('\n\n');
  }
  window.addEventListener(
    'error',
    (event) => {
      var target = event.target;
      if (target && target !== window && target.tagName !== 'SCRIPT' && target.tagName !== 'LINK') return;
      if (target && target !== window && (target.src || target.href)) {
        const kept = keep('failed to load: ' + (target.src || target.href));
        // Safari keeps sessionStorage for weeks, so the recovery record is keyed by the failed URL, not the tab.
        try {
          const failedUrl = String(target.src || target.href);
          if (sessionStorage.getItem('easyhub.shell-recovered') !== failedUrl && window.caches) {
            sessionStorage.setItem('easyhub.shell-recovered', failedUrl);
            void caches.delete('easyhub-shell-v1').then(
              () => {
                location.reload();
              },
              () => {
                location.reload();
              }
            );
            return;
          }
        } catch (recoveryError) {
          /* fall through to the overlay */
        }
        if (!kept) return;
      } else if (
        !keep(
          String(event.message || event.type) + ' @ ' + String(event.filename || '') + ':' + String(event.lineno || 0)
        )
      ) {
        return;
      }
      setTimeout(overlay, 400);
    },
    true
  );
  window.addEventListener('unhandledrejection', (event) => {
    var reason = event.reason;
    if (!keep('unhandledrejection: ' + String((reason && (reason.stack || reason.message)) || reason))) return;
    setTimeout(overlay, 400);
  });
  setTimeout(() => {
    deadlineReached = true;
    overlay();
  }, 30000);
})();
