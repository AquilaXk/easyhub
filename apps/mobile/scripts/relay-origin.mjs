// The phone build's relay origin has one home: EASYHUB_MOBILE_RELAY_ORIGIN.
// Empty means the build names no relay; otherwise it must be a bare https
// origin (plain http only on loopback for local development).
export const RELAY_ORIGIN_ENV = 'EASYHUB_MOBILE_RELAY_ORIGIN';
const LOOPBACK_HOSTS = new Set(['localhost', '127.0.0.1', '::1']);

/** Trim, validate and normalize a relay origin; '' for an unset value. */
export function resolveMobileRelayOrigin(raw) {
  const text = String(raw ?? '').trim();
  if (!text) return '';
  let url;
  try {
    url = new URL(text);
  } catch {
    throw new Error(
      `${RELAY_ORIGIN_ENV} must be a valid URL origin (for example https://relay.example.com), got ${JSON.stringify(text)}.`
    );
  }
  const host = url.hostname.toLowerCase().replace(/^\[|\]$/gu, '');
  const loopback = LOOPBACK_HOSTS.has(host);
  if (url.protocol !== 'https:' && !(url.protocol === 'http:' && loopback)) {
    throw new Error(
      `${RELAY_ORIGIN_ENV} must use https:// (http:// is allowed only on loopback development hosts), got ${JSON.stringify(url.protocol)}.`
    );
  }
  if (url.username || url.password) {
    throw new Error(`${RELAY_ORIGIN_ENV} must not contain credentials.`);
  }
  if (url.pathname !== '/' || url.search || url.hash) {
    throw new Error(
      `${RELAY_ORIGIN_ENV} must be an origin only (scheme://host[:port], no path, query or fragment), got ${JSON.stringify(text)}.`
    );
  }
  return url.origin;
}
