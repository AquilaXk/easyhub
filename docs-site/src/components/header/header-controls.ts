import { formatStarCount } from '../../data/github-stars';

const docEl = document.documentElement;

export function initThemeSwitcher(): void {
	type ThemeChoice = 'auto' | 'light' | 'dark';
	const CYCLE: readonly ThemeChoice[] = ['auto', 'light', 'dark'];
	const STORAGE_KEY = 'starlight-theme';
	// COUPLING: matches --theme-vt-duration default in custom.css.
	const REVEAL_MS = 520;
	const lightSchemeQuery = window.matchMedia('(prefers-color-scheme: light)');
	const themeButtons = Array.from(document.querySelectorAll<HTMLButtonElement>('.theme-cycle'));

	const osTheme = (): 'light' | 'dark' => (lightSchemeQuery.matches ? 'light' : 'dark');

	const readStoredChoice = (): ThemeChoice => {
		try {
			const raw = localStorage.getItem(STORAGE_KEY);
			return raw === 'light' || raw === 'dark' ? raw : 'auto';
		} catch {
			return 'auto';
		}
	};

	const writeStoredChoice = (choice: ThemeChoice): void => {
		try {
			localStorage.setItem(STORAGE_KEY, choice === 'auto' ? '' : choice);
		} catch {
			// Storage may be unavailable in private contexts; apply to DOM only.
		}
	};

	const updateButtonUi = (choice: ThemeChoice): void => {
		for (const btn of themeButtons) {
			const label = btn.dataset[`${choice}Label`] ?? choice;
			btn.dataset.themeValue = choice;
			const textNode = btn.querySelector<HTMLElement>('[data-theme-label]');
			if (textNode) textNode.textContent = label;
			for (const icon of btn.querySelectorAll<HTMLElement>('[data-theme-icon]')) {
				icon.hidden = icon.dataset.themeIcon !== choice;
			}
			const prefix = btn.dataset.themeName ?? 'Theme';
			btn.title = `${prefix}: ${label}`;
			btn.setAttribute('aria-label', `${prefix}: ${label}. ${btn.dataset.cycleHint ?? ''}`.trim());
		}
	};

	const updateStarlightSelects = (choice: ThemeChoice): void => {
		for (const select of document.querySelectorAll<HTMLSelectElement>('starlight-theme-select select')) {
			if (select.value !== choice) select.value = choice;
		}
	};

	const applyChoice = (choice: ThemeChoice): void => {
		docEl.dataset.theme = choice === 'auto' ? osTheme() : choice;
		writeStoredChoice(choice);
		updateButtonUi(choice);
		updateStarlightSelects(choice);
	};

	let activeVtGeneration = 0;

	const runCircularReveal = (
		trigger: HTMLButtonElement,
		commit: () => void,
		origin: { x: number; y: number } | null,
	): void => {
		const isSafariWebKit =
			/AppleWebKit/.test(navigator.userAgent) && !/Chrome|Chromium|Edg|OPR/.test(navigator.userAgent);
		const reduced = matchMedia('(prefers-reduced-motion: reduce)').matches;
		if (typeof document.startViewTransition !== 'function' || isSafariWebKit || reduced) {
			commit();
			return;
		}
		const box = trigger.getBoundingClientRect();
		const cx = origin?.x ?? box.left + box.width / 2;
		const cy = origin?.y ?? box.top + box.height / 2;
		const vw = window.visualViewport?.width ?? innerWidth;
		const vh = window.visualViewport?.height ?? innerHeight;
		const maxRadius = Math.hypot(Math.max(cx, vw - cx), Math.max(cy, vh - cy));

		const generation = ++activeVtGeneration;
		docEl.dataset.themeVt = '';
		docEl.style.setProperty('--theme-vt-duration', `${REVEAL_MS}ms`);
		const vt = document.startViewTransition(commit);
		vt.finished
			.catch(() => {})
			.finally(() => {
				if (generation !== activeVtGeneration) return;
				delete docEl.dataset.themeVt;
				docEl.style.removeProperty('--theme-vt-duration');
			});
		vt.ready
			.then(() => {
				if (generation !== activeVtGeneration) return;
				docEl.animate(
					{
						clipPath: [`circle(0px at ${cx}px ${cy}px)`, `circle(${maxRadius}px at ${cx}px ${cy}px)`],
					},
					{
						duration: REVEAL_MS,
						easing: 'ease-in-out',
						fill: 'forwards',
						pseudoElement: '::view-transition-new(root)',
					},
				);
			})
			.catch(() => {});
	};

	applyChoice(readStoredChoice());

	for (const btn of themeButtons) {
		let pointerOrigin: { x: number; y: number } | null = null;
		btn.addEventListener('pointerdown', (event) => {
			if (event.isPrimary) pointerOrigin = { x: event.clientX, y: event.clientY };
		});
		btn.addEventListener('click', () => {
			const current = (btn.dataset.themeValue as ThemeChoice | undefined) ?? 'auto';
			const next = CYCLE[(CYCLE.indexOf(current) + 1) % CYCLE.length] ?? 'auto';
			const origin = pointerOrigin;
			pointerOrigin = null;
			const nextResolved = next === 'auto' ? osTheme() : next;
			if (nextResolved === docEl.dataset.theme) {
				applyChoice(next);
				return;
			}
			runCircularReveal(btn, () => applyChoice(next), origin);
		});
	}

	lightSchemeQuery.addEventListener('change', () => {
		if (readStoredChoice() === 'auto') applyChoice('auto');
	});
	window.addEventListener('storage', (event) => {
		if (event.key === STORAGE_KEY) applyChoice(readStoredChoice());
	});
	new MutationObserver(() => updateButtonUi(readStoredChoice())).observe(docEl, {
		attributeFilter: ['data-theme'],
	});
	for (const select of document.querySelectorAll<HTMLSelectElement>('starlight-theme-select select')) {
		select.addEventListener('change', () => updateButtonUi(readStoredChoice()));
	}
}

export function initStarCounterIntro(): void {
	const badge = document.querySelector<HTMLElement>('.github-link [data-gh-stars]');
	const targetTotal = Number(badge?.dataset.ghStars);
	if (!badge || !Number.isFinite(targetTotal) || targetTotal <= 0) return;

	const reducedQuery = matchMedia('(prefers-reduced-motion: reduce)');
	if (reducedQuery.matches) return;

	const SESSION_KEY = 'eh-gh-count';
	try {
		if (sessionStorage.getItem(SESSION_KEY) === '1') return;
		sessionStorage.setItem(SESSION_KEY, '1');
	} catch {
		return;
	}

	const finalLabel = (badge.textContent ?? '').trim();
	const DURATION_MS = 1400;
	const startedAt = performance.now();
	let rafId = 0;

	const finishImmediately = () => {
		cancelAnimationFrame(rafId);
		badge.textContent = finalLabel;
		badge.style.filter = '';
		badge.style.transform = '';
	};

	reducedQuery.addEventListener(
		'change',
		() => {
			if (reducedQuery.matches) finishImmediately();
		},
		{ once: true },
	);

	const tick = (now: number) => {
		const progress = Math.min(1, (now - startedAt) / DURATION_MS);
		const remaining = 1 - progress;
		const eased = 1 - remaining * remaining * remaining * remaining;
		const velocity = 4 * remaining * remaining * remaining;

		if (progress >= 1) {
			finishImmediately();
			return;
		}
		badge.textContent = formatStarCount(Math.round(targetTotal * eased));
		badge.style.filter = `blur(${Math.min(2.5, velocity * 2.5).toFixed(2)}px)`;
		badge.style.transform = `scaleX(${(1 + velocity * 0.06).toFixed(3)})`;
		rafId = requestAnimationFrame(tick);
	};

	rafId = requestAnimationFrame(tick);
}
