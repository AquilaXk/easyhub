// Localized Source Control commit timestamps powered by Intl.RelativeTimeFormat
// and Intl.DateTimeFormat, cached per locale for low-overhead virtualized lists.
import { uiFormatLocale } from './i18n';
import { timeFormatOptions } from './time-format-preference';

const RELATIVE_FORMATTERS = new Map<string, Intl.RelativeTimeFormat>();
const ABSOLUTE_FORMATTERS = new Map<string, Intl.DateTimeFormat>();

const SECOND_MS = 1000;
const MINUTE_SEC = 60;
const HOUR_SEC = 3600;
const DAY_SEC = 86_400;
const WEEK_SEC = 604_800;
const MONTH_SEC = 2_592_000;
const YEAR_SEC = 31_536_000;

function relativeFormatter(locale: string): Intl.RelativeTimeFormat {
  let formatter = RELATIVE_FORMATTERS.get(locale);
  if (!formatter) {
    formatter = new Intl.RelativeTimeFormat(locale, { numeric: 'auto', style: 'long' });
    RELATIVE_FORMATTERS.set(locale, formatter);
  }
  return formatter;
}

function absoluteFormatter(locale: string, hourCycle?: Intl.DateTimeFormatOptions['hourCycle']): Intl.DateTimeFormat {
  const cacheKey = `${locale}|${hourCycle ?? 'default'}`;
  let formatter = ABSOLUTE_FORMATTERS.get(cacheKey);
  if (!formatter) {
    formatter = new Intl.DateTimeFormat(locale, {
      dateStyle: 'medium',
      timeStyle: 'short',
      ...(hourCycle ? { hourCycle } : {}),
    });
    ABSOLUTE_FORMATTERS.set(cacheKey, formatter);
  }
  return formatter;
}

/** Formats a commit's `authoredAt` ISO timestamp as a localized relative time string.
 *  Falls back to `fallbackWhen` when `authoredAt` is absent or unparseable. */
export function formatScmCommitRelativeTime(
  authoredAt: string | undefined,
  fallbackWhen = '',
  options?: { locale?: string; now?: number }
): string {
  const trimmedFallback = fallbackWhen.trim();
  if (!authoredAt) return trimmedFallback;
  const timestamp = Date.parse(authoredAt);
  if (!Number.isFinite(timestamp)) return trimmedFallback;

  const now = options?.now ?? Date.now();
  const locale = options?.locale ?? uiFormatLocale();
  const rtf = relativeFormatter(locale);
  const diffSeconds = Math.round((timestamp - now) / SECOND_MS);
  const absSeconds = Math.abs(diffSeconds);

  if (absSeconds < 45) return rtf.format(0, 'second');
  if (absSeconds < HOUR_SEC) return rtf.format(Math.round(diffSeconds / MINUTE_SEC), 'minute');
  if (absSeconds < DAY_SEC) return rtf.format(Math.round(diffSeconds / HOUR_SEC), 'hour');
  if (absSeconds < WEEK_SEC) return rtf.format(Math.round(diffSeconds / DAY_SEC), 'day');
  if (absSeconds < MONTH_SEC) return rtf.format(Math.round(diffSeconds / WEEK_SEC), 'week');
  if (absSeconds < YEAR_SEC) return rtf.format(Math.round(diffSeconds / MONTH_SEC), 'month');
  return rtf.format(Math.round(diffSeconds / YEAR_SEC), 'year');
}

/** Formats a commit's `authoredAt` ISO timestamp as a localized date+time string
 *  for tooltips and accessibility metadata. Returns '' when unparseable. */
export function formatScmCommitAbsoluteTime(
  authoredAt: string | undefined,
  options?: { locale?: string; hourCycle?: Intl.DateTimeFormatOptions['hourCycle'] }
): string {
  if (!authoredAt) return '';
  const timestamp = Date.parse(authoredAt);
  if (!Number.isFinite(timestamp)) return '';

  const locale = options?.locale ?? uiFormatLocale();
  const hourCycle = options?.hourCycle ?? timeFormatOptions().hourCycle;
  return absoluteFormatter(locale, hourCycle).format(new Date(timestamp));
}
