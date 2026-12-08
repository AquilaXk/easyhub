// Build-time GitHub stargazer fetcher and compact counter formatter for the
// EasyHub docs site. Performs at most one unauthenticated request per build
// and fails closed (returning null) on offline mode, timeout, oversized body,
// HTTP error, or unexpected payload.

export const GITHUB_REPO = 'AquilaXk/easyhub';
export const GITHUB_URL = `https://github.com/${GITHUB_REPO}`;
export const GITHUB_API_URL = `https://api.github.com/repos/${GITHUB_REPO}`;

// WHY: bound static build latency when GitHub API is unreachable or throttled.
const REQUEST_TIMEOUT_MS = 5_000;
// WHY: cap unauthenticated API payload size before JSON parsing.
const MAX_PAYLOAD_BYTES = 256 * 1024;

let cachedRequest: Promise<number | null> | null = null;

function isOfflineMode(): boolean {
	const env = (globalThis as { process?: { env?: Record<string, string | undefined> } }).process?.env;
	return env?.EASYHUB_DOCS_OFFLINE === '1';
}

function extractStarCount(payload: unknown): number | null {
	if (!payload || typeof payload !== 'object') return null;
	const raw = (payload as Record<string, unknown>).stargazers_count;
	return typeof raw === 'number' && Number.isSafeInteger(raw) && raw >= 0 ? raw : null;
}

async function fetchRepoStars(): Promise<number | null> {
	try {
		const response = await fetch(GITHUB_API_URL, {
			headers: {
				accept: 'application/vnd.github+json',
				'user-agent': 'easyhub-docs-build',
			},
			signal: AbortSignal.timeout(REQUEST_TIMEOUT_MS),
		});
		if (!response.ok) return null;

		const declaredLength = Number(response.headers.get('content-length') ?? '0');
		if (Number.isFinite(declaredLength) && declaredLength > MAX_PAYLOAD_BYTES) {
			return null;
		}

		const body = await response.text();
		if (body.length > MAX_PAYLOAD_BYTES) return null;
		return extractStarCount(JSON.parse(body));
	} catch {
		return null;
	}
}

/** Resolve repository stargazer count once per build; null when unavailable. */
export function getStarCount(): Promise<number | null> {
	if (isOfflineMode()) return Promise.resolve(null);
	cachedRequest ??= fetchRepoStars();
	return cachedRequest;
}

function formatTenths(scaledTenths: number, suffix: 'k' | 'm'): string {
	const whole = Math.floor(scaledTenths / 10);
	const frac = scaledTenths % 10;
	return frac === 0 ? `${whole}${suffix}` : `${whole}.${frac}${suffix}`;
}

/**
 * Format a star count compactly (e.g. 999, 1k, 1.2k, 23.4k, 123k, 1.2m),
 * always flooring so displayed counts never overstate actual stargazers.
 */
export function formatStarCount(count: number): string {
	if (!Number.isFinite(count) || count < 0) return '0';
	const total = Math.floor(count);
	if (total < 1_000) return String(total);
	if (total < 100_000) return formatTenths(Math.floor(total / 100), 'k');
	if (total < 1_000_000) return `${Math.floor(total / 1_000)}k`;
	return formatTenths(Math.floor(total / 100_000), 'm');
}
