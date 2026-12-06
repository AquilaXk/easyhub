// Pure, fail-closed GitHub Releases asset resolver for EasyHub desktop builds.
// Used by Landing.astro at runtime and covered directly by unit tests.

export type AssetKey =
	| 'macArm64'
	| 'macX64'
	| 'winX64'
	| 'linuxAppImage'
	| 'linuxDeb'
	| 'linuxArm64AppImage'
	| 'linuxArm64Deb';

export interface GitHubReleaseAsset {
	name?: unknown;
	browser_download_url?: unknown;
}

export interface GitHubReleasePayload {
	tag_name?: unknown;
	draft?: unknown;
	prerelease?: unknown;
	assets?: unknown;
}

export interface ResolvedDesktopRelease {
	tagName: string | null;
	assets: Partial<Record<AssetKey, string>>;
}

const ASSET_PATTERNS: Record<AssetKey, RegExp> = {
	macArm64: /^easyhub-desktop-mac-arm64\.dmg$/,
	macX64: /^easyhub-desktop-mac-x64\.dmg$/,
	winX64: /^easyhub-desktop-win-x64\.exe$/,
	linuxAppImage: /^easyhub-desktop-linux-x86_64\.AppImage$/,
	linuxDeb: /^easyhub-desktop-linux-amd64\.deb$/,
	linuxArm64AppImage: /^easyhub-desktop-linux-arm64\.AppImage$/,
	linuxArm64Deb: /^easyhub-desktop-linux-arm64\.deb$/,
};

const ASSET_KEYS = Object.keys(ASSET_PATTERNS) as AssetKey[];

// WHY: fail-closed check prevents non-HTTPS or cross-origin redirect URLs from
// an unexpected API payload from being written into download link hrefs.
export function isSafeReleaseDownloadUrl(url: unknown, repo: string): url is string {
	if (typeof url !== 'string' || !repo) return false;
	const expectedPrefix = `https://github.com/${repo.toLowerCase()}/releases/download/`;
	try {
		const parsed = new URL(url);
		if (parsed.protocol !== 'https:' || parsed.hostname.toLowerCase() !== 'github.com') {
			return false;
		}
		return `${parsed.origin}${parsed.pathname}`.toLowerCase().startsWith(expectedPrefix);
	} catch {
		return false;
	}
}

/**
 * Pick the newest published, non-prerelease GitHub release that carries at
 * least one matching EasyHub desktop installer asset, skipping non-desktop
 * releases such as `voice-runtime-v*`, `graph-v*`, or `effort-judge-v*`.
 */
export function resolveDesktopRelease(
	payload: unknown,
	repo: string,
): ResolvedDesktopRelease | null {
	if (!Array.isArray(payload) || !repo) return null;

	for (const entry of payload) {
		if (!entry || typeof entry !== 'object') continue;
		const rel = entry as GitHubReleasePayload;
		if (rel.draft === true || rel.prerelease === true) continue;
		if (!Array.isArray(rel.assets)) continue;

		const matched: Partial<Record<AssetKey, string>> = {};
		let count = 0;

		for (const rawAsset of rel.assets) {
			if (!rawAsset || typeof rawAsset !== 'object') continue;
			const asset = rawAsset as GitHubReleaseAsset;
			if (typeof asset.name !== 'string') continue;
			const key = ASSET_KEYS.find((k) => ASSET_PATTERNS[k].test(asset.name as string));
			if (!key) continue;
			if (!isSafeReleaseDownloadUrl(asset.browser_download_url, repo)) continue;
			matched[key] = asset.browser_download_url;
			count += 1;
		}

		if (count > 0) {
			const tagName =
				typeof rel.tag_name === 'string' && rel.tag_name.trim().length > 0
					? rel.tag_name.trim()
					: null;
			return { tagName, assets: matched };
		}
	}

	return null;
}
