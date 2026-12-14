import { resolveDesktopRelease, type AssetKey } from '../../data/release-assets';

type DesktopOs = 'macos' | 'windows' | 'linux' | '';

interface NavigatorWithUaData extends Navigator {
	userAgentData?: {
		platform?: string;
		getHighEntropyValues?: (hints: string[]) => Promise<{ architecture?: string }>;
	};
}

export function setupPlatformDownloads(): void {
	const nav = navigator as NavigatorWithUaData;
	const uaPlatform = nav.userAgentData?.platform || navigator.userAgent || '';
	const combinedUa = `${uaPlatform} ${navigator.userAgent}`;
	const isHandheld =
		/iphone|ipad|ipod|android|cros|mobile/i.test(combinedUa) ||
		(/mac/i.test(uaPlatform) && navigator.maxTouchPoints > 1);

	const detectedOs: DesktopOs = isHandheld
		? ''
		: /mac/i.test(uaPlatform)
			? 'macos'
			: /win/i.test(uaPlatform)
				? 'windows'
				: /linux|x11/i.test(uaPlatform)
					? 'linux'
					: '';

	const promotePlatform = (os: Exclude<DesktopOs, ''>) => {
		const heroBtn = document.getElementById('lp-hero-download');
		const heroLabel = document.getElementById('lp-hero-download-label');
		const labelKey = `label${os[0].toUpperCase()}${os.slice(1)}`;
		const osLabel = heroBtn?.dataset[labelKey];
		if (heroLabel && osLabel) heroLabel.textContent = osLabel;

		const primaryCard = document.querySelector<HTMLElement>(`.lp-dl-card[data-platform="${os}"]`);
		if (!primaryCard) return;
		primaryCard.setAttribute('data-recommended', '');

		const drawer = document.querySelector<HTMLDetailsElement>('.lp-dl-more');
		const drawerGrid = drawer?.querySelector<HTMLElement>('.lp-dl-more-grid');
		if (!drawer || !drawerGrid) return;

		document
			.querySelectorAll<HTMLElement>('.lp-dl-grid .lp-dl-card:not([data-recommended])')
			.forEach((secondaryCard) => {
				// Cards tucked inside a closed <details> must appear immediately upon expand.
				secondaryCard.removeAttribute('data-reveal');
				secondaryCard.style.removeProperty('--rd');
				secondaryCard.classList.add('is-in');
				drawerGrid.append(secondaryCard);
			});
		drawer.hidden = false;
	};

	const applyLinuxArm64Labels = () => {
		const meta = document.querySelector<HTMLElement>('[data-lp-linux-meta]');
		if (meta) meta.textContent = 'ARM64 · .AppImage';
		const fmt = document.querySelector<HTMLElement>('[data-lp-linux-fmt]');
		if (fmt) fmt.textContent = 'arm64 .AppImage';
		const primary = document.querySelector<HTMLAnchorElement>('[data-lp-asset="linuxAppImage"]');
		if (primary) primary.dataset.lpAsset = 'linuxArm64AppImage';
		const alt = document.querySelector<HTMLAnchorElement>('[data-lp-asset="linuxDeb"]');
		if (alt) {
			alt.dataset.lpAsset = 'linuxArm64Deb';
			alt.textContent = '.deb package (ARM64)';
		}
	};

	const osDetectionReady = (async () => {
		if (detectedOs === 'linux') {
			if (nav.userAgentData?.getHighEntropyValues) {
				try {
					const hints = await nav.userAgentData.getHighEntropyValues(['architecture']);
					if (hints.architecture === 'arm') {
						applyLinuxArm64Labels();
						promotePlatform('linux');
					} else if (hints.architecture === 'x86') {
						promotePlatform('linux');
					}
				} catch {
					// Leave all three desktop cards visible when architecture hints are restricted.
				}
			} else if (/aarch64|arm64/i.test(navigator.userAgent)) {
				applyLinuxArm64Labels();
				promotePlatform('linux');
			} else if (/x86_64|amd64|x64/i.test(navigator.userAgent)) {
				promotePlatform('linux');
			}
		} else if (detectedOs) {
			promotePlatform(detectedOs);
		}
	})();

	const repo = document.querySelector<HTMLElement>('.lp')?.dataset.githubRepo;
	if (!repo) return;

	// WHY: runtime-only tags share the repository; fetch 30 releases to locate the latest desktop build.
	const RELEASES_TIMEOUT_MS = 6_000;
	const signal =
		typeof AbortSignal !== 'undefined' && typeof AbortSignal.timeout === 'function'
			? AbortSignal.timeout(RELEASES_TIMEOUT_MS)
			: undefined;

	Promise.all([
		osDetectionReady,
		fetch(`https://api.github.com/repos/${repo}/releases?per_page=30`, {
			headers: { accept: 'application/vnd.github+json' },
			signal,
		}).then((res) => (res.ok ? res.json() : Promise.reject(res.status))),
	])
		.then(([, payload]) => {
			const release = resolveDesktopRelease(payload, repo);
			if (!release) return;
			for (const [assetKey, href] of Object.entries(release.assets) as [AssetKey, string][]) {
				const anchor = document.querySelector<HTMLAnchorElement>(`[data-lp-asset="${assetKey}"]`);
				if (anchor) anchor.href = href;
			}
			const versionNode = document.querySelector<HTMLElement>('[data-lp-version]');
			if (versionNode && release.tagName) {
				versionNode.textContent = release.tagName;
				versionNode.closest('[data-lp-version-wrap]')?.removeAttribute('hidden');
			}
		})
		.catch(() => {});
}
