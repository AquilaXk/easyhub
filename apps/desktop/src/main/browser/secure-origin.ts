/** `scheme://host[:port]` of an HTTPS URL with no credentials; '' otherwise. */
export function secureOrigin(value: string): string {
  try {
    const url = new URL(value);
    if (url.protocol !== 'https:' || url.username || url.password) return '';
    return url.origin;
  } catch {
    return '';
  }
}

/** Strips at most one leading `www.` label when the bare host still has a dot
 *  (so `www.example.com` -> `example.com`, while `www.com` stays `www.com`). */
export function canonicalWwwHost(hostname: string): string {
  const lower = hostname.toLowerCase();
  if (lower.startsWith('www.')) {
    const bare = lower.slice(4);
    if (bare.includes('.')) return bare;
  }
  return lower;
}

/** True when both inputs are valid HTTPS origins without credentials and are identical. */
export function isExactSecureOrigin(stored: string, target: string): boolean {
  const a = secureOrigin(stored);
  const b = secureOrigin(target);
  return Boolean(a && b && a === b);
}

/** True when `stored` and `target` are valid HTTPS origins with the same port
 *  and either the same hostname or a single `www.` prefix difference
 *  (`example.com` <-> `www.example.com`). */
export function originMatchesWithWww(stored: string, target: string): boolean {
  const aOrigin = secureOrigin(stored);
  const bOrigin = secureOrigin(target);
  if (!aOrigin || !bOrigin) return false;
  if (aOrigin === bOrigin) return true;
  const a = new URL(aOrigin);
  const b = new URL(bOrigin);
  if (a.port !== b.port) return false;
  return canonicalWwwHost(a.hostname) === canonicalWwwHost(b.hostname);
}
