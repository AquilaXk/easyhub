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

async function readBoundedUtf8(response: Response, maxBytes: number): Promise<string | null> {
	const declaredRaw = response.headers.get('content-length');
	if (declaredRaw !== null) {
		const declaredLength = Number(declaredRaw);
		if (Number.isFinite(declaredLength) && declaredLength > maxBytes) {
			await response.body?.cancel();
			return null;
		}
	}

	if (!response.body) {
		const buf = await response.arrayBuffer();
		if (buf.byteLength > maxBytes) return null;
		return new TextDecoder('utf-8').decode(buf);
	}

	const reader = response.body.getReader();
	const decoder = new TextDecoder('utf-8');
	let totalBytes = 0;
	let out = '';

	try {
		while (true) {
			const { done, value } = await reader.read();
			if (done) break;
			if (!value) continue;
			totalBytes += value.byteLength;
			if (totalBytes > maxBytes) {
				await reader.cancel();
				return null;
			}
			out += decoder.decode(value, { stream: true });
		}
		out += decoder.decode();
		return out;
	} finally {
		reader.releaseLock();
	}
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
		if (!response.ok) {
			await response.body?.cancel();
			return null;
		}

		const body = await readBoundedUtf8(response, MAX_PAYLOAD_BYTES);
		if (body === null) return null;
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
