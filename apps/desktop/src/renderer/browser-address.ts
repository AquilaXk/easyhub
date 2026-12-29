function isValidIpv4(host: string): boolean {
  const parts = host.split('.');
  if (parts.length !== 4) return false;
  return parts.every((part) => /^\d{1,3}$/.test(part) && Number(part) >= 0 && Number(part) <= 255);
}

/** True for bare `localhost`, IPv4, or bracketed IPv6 host-shaped address inputs
 *  (with optional `:port` and `/path?query#hash`) that should default to `http://`. */
function isLocalOrIpAddress(text: string): boolean {
  if (/^localhost(?::\d{1,5})?(?:[/?#]\S*)?$/i.test(text)) return true;
  const ipv4 = text.match(/^(\d{1,3}(?:\.\d{1,3}){3})(?::\d{1,5})?(?:[/?#]\S*)?$/);
  if (ipv4 && isValidIpv4(ipv4[1])) return true;
  if (/^\[[0-9a-f:.]+\](?::\d{1,5})?(?:[/?#]\S*)?$/i.test(text)) return true;
  return false;
}

/** Address-bar entry → URL: explicit schemes pass through, bare localhost and
 *  IPv4/IPv6 addresses default to http://, other host-shaped text gets https://,
 *  anything else becomes a web search. */
export function normalizeAddressInput(input: string): string {
  const text = input.trim();
  if (!text) return '';
  if (/^https?:/i.test(text)) return text;
  if (!/\s/.test(text)) {
    if (isLocalOrIpAddress(text)) return `http://${text}`;
    if (/^[\w.-]+\.[a-z]{2,}(?::\d{1,5})?(?:[/?#]\S*)?$/i.test(text)) return `https://${text}`;
  }
  return `https://www.google.com/search?q=${encodeURIComponent(text)}`;
}
