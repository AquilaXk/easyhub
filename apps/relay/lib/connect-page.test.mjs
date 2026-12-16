import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';

import { sendAppPage } from './app-page.mjs';
import { LOGO_SRC, sendConnectPage } from './connect-page.mjs';

const BRAND_RIBBON = readFileSync(new URL('../../../design/brand/easyhub-ribbon.svg', import.meta.url), 'utf8');
const LOGO_SVG = decodeURIComponent(LOGO_SRC.split(',')[1]);

const capture = (send) => {
  const result = { headers: {}, body: '' };
  send(
    { method: 'GET', url: '/' },
    {
      writeHead: (_status, headers) => {
        result.headers = headers;
        return { end: (html) => (result.body = html) };
      },
    }
  );
  return result;
};

for (const [name, send] of [
  ['/connect', sendConnectPage],
  ['/app', sendAppPage],
]) {
  test(`${name} carries its logo inline, not from a relay-root asset`, () => {
    const { headers, body } = capture(send);
    assert.ok(LOGO_SRC.startsWith('data:image/svg+xml,%3Csvg'));
    assert.ok(body.includes(`<img class="mxp-logo" src="${LOGO_SRC}"`));
    assert.doesNotMatch(body, /src="\/easyhub-logo-titanium\.svg"/);
    assert.match(headers['Content-Security-Policy'], /img-src data:;/);
    assert.equal(decodeURIComponent(LOGO_SRC.split(',')[1]).includes('<svg'), true);
    assert.equal(LOGO_SVG, BRAND_RIBBON, `${name}: logo is the ribbon brand master`);
    assert.match(LOGO_SVG, /<linearGradient id="main-grad"/);
    assert.match(LOGO_SVG, /<linearGradient id="mid-grad"/);
    assert.match(LOGO_SVG, /aria-label="EasyHub ribbon"/);
    assert.doesNotMatch(LOGO_SVG, /#0A0A0A/i, 'no old black tile');
    assert.doesNotMatch(LOGO_SVG, /M396\.800923/, 'no old white glyph');
    assert.doesNotMatch(LOGO_SVG, /viewBox="0 0 1024 1024"/, 'no old glyph canvas');
  });
}
