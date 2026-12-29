/** Sites treat the app and Electron tokens as an unsupported or automated browser. The brands stay the engine's own: Cloudflare Turnstile fails verification (error 600010) when they disagree with the user agent. */
export function browserPartitionUserAgent(defaultAgent: string): string {
  return defaultAgent
    .replace(/\s*\b(?:easyhub[\w-]*|Electron)\/\S+/gi, '')
    .replace(/\bChrome\/(\d+)[\d.]*/, 'Chrome/$1.0.0.0')
    .replace(/\s{2,}/g, ' ')
    .trim();
}

const APP_BRAND_TOKEN = /(?:easyhub|electron)/i;

/** Removes app/Electron brand tokens from `Sec-CH-UA*` client hint lists and
 *  strips `X-Requested-With` so identity providers (e.g. Google sign-in) do
 *  not reject the embedded Chromium browser while keeping Chromium's real
 *  engine brand and security headers intact. */
export function sanitizeBrowserRequestHeaders(headers: Record<string, string>): Record<string, string> {
  const next: Record<string, string> = {};
  for (const [name, value] of Object.entries(headers)) {
    const lower = name.toLowerCase();
    if (lower === 'x-requested-with') continue;
    if (lower === 'sec-ch-ua' || lower === 'sec-ch-ua-full-version-list') {
      const kept = String(value)
        .split(',')
        .map((part) => part.trim())
        .filter((part) => part && !APP_BRAND_TOKEN.test(part));
      if (kept.length) next[name] = kept.join(', ');
      continue;
    }
    next[name] = value;
  }
  return next;
}

/** Chrome's default Accept-Language for a system language list: each regional
 *  tag followed by its base language, as Chrome seeds a new profile
 *  ("ko-KR,ko,en-US,en"). */
export function browserAcceptLanguages(preferred: string[]): string {
  const languages: string[] = [];
  for (const tag of preferred) {
    const trimmed = String(tag || '').trim();
    if (!trimmed) continue;
    if (!languages.includes(trimmed)) languages.push(trimmed);
    const base = trimmed.split('-')[0];
    if (base && !languages.includes(base)) languages.push(base);
  }
  return languages.join(',');
}
