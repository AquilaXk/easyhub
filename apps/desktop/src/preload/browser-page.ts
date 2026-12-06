import { ipcRenderer, webFrame } from 'electron';
import { BROWSER_PAGE_LOGIN_CHANNEL, installBrowserLoginCapture } from './browser-login-capture';

// A zoom set through webFrame is this page's own level; other pages of the site do not share it.
webFrame.setZoomFactor(ipcRenderer.sendSync('easyhub-browser-page-zoom'));

// Capture main-frame HTTPS sign-in submissions so main can offer to save them to the encrypted vault.
if (window.top === window && window.location.protocol === 'https:') {
  installBrowserLoginCapture({
    document,
    window,
    send: (signal) => ipcRenderer.send(BROWSER_PAGE_LOGIN_CHANNEL, signal),
  });
}
